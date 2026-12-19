// The fan helper's connection, both ends, and the helper's registration with macOS.
//
// The wire is XPC dictionaries with three integers — an operation, a fan, a speed — and a reply
// that carries an error's text or nothing. Nothing else is decoded: no key, path, command or
// argument crosses into the privileged process.
//
// The helper trusts a connection only when the process at its other end is validly signed,
// carries the app's identifier, and was signed with the very certificates the helper was.
// An empty (ad-hoc) certificate list never matches.

#import <Foundation/Foundation.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/IOMessage.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#import <Security/Security.h>
#import <ServiceManagement/ServiceManagement.h>
#import <bsm/libbsm.h>
#import <xpc/xpc.h>

// Exported by libxpc and used by every helper that checks its caller; not in the public header.
extern void xpc_connection_get_audit_token(xpc_connection_t connection, audit_token_t *token);

typedef struct {
    void *context;
    int (*accept)(void *context, uint64_t connection);
    void (*closed)(void *context, uint64_t connection);
    // A malloc'd UTF-8 error, or NULL for success. 0 ping, 1 set, 2 automatic, 3 restore.
    char *(*handle)(void *context, uint64_t connection, int operation, int64_t fan, int64_t rpm);
    void (*will_sleep)(void *context);
    void (*tick)(void *context);
} bbn_fan_server;

// Every callback runs here: the helper's state has one thread.
static dispatch_queue_t hardware_queue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        queue = dispatch_queue_create("sh.baboon.app.rust.fans.hardware", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_UTILITY, 0));
    });
    return queue;
}

static NSDictionary *signing_information(SecCodeRef code) {
    SecStaticCodeRef fixed = NULL;
    if (SecCodeCopyStaticCode(code, kSecCSDefaultFlags, &fixed) != errSecSuccess || !fixed) return nil;
    CFDictionaryRef result = NULL;
    OSStatus status = SecCodeCopySigningInformation(fixed, kSecCSSigningInformation, &result);
    CFRelease(fixed);
    if (status != errSecSuccess || !result) return nil;
    return CFBridgingRelease(result);
}

static NSArray<NSData *> *certificate_data(NSDictionary *information) {
    NSArray *certificates = information[(__bridge NSString *)kSecCodeInfoCertificates];
    if (![certificates isKindOfClass:NSArray.class] || certificates.count == 0) return nil;
    NSMutableArray<NSData *> *out = [NSMutableArray array];
    for (id certificate in certificates) {
        NSData *data = CFBridgingRelease(SecCertificateCopyData((__bridge SecCertificateRef)certificate));
        if (!data) return nil;
        [out addObject:data];
    }
    return out;
}

// Whether the live process behind a connection is the app, signed as this process is.
static bool peer_is_the_app(xpc_connection_t connection, const char *identifier) {
    audit_token_t token;
    xpc_connection_get_audit_token(connection, &token);
    NSData *tokenData = [NSData dataWithBytes:&token length:sizeof(token)];
    SecCodeRef guest = NULL;
    NSDictionary *attributes = @{(__bridge NSString *)kSecGuestAttributeAudit : tokenData};
    if (SecCodeCopyGuestWithAttributes(NULL, (__bridge CFDictionaryRef)attributes, kSecCSDefaultFlags, &guest) != errSecSuccess || !guest) return false;
    bool trusted = false;
    SecCodeRef own = NULL;
    if (SecCodeCheckValidity(guest, kSecCSDefaultFlags, NULL) == errSecSuccess && SecCodeCopySelf(kSecCSDefaultFlags, &own) == errSecSuccess && own) {
        NSDictionary *sender = signing_information(guest);
        NSDictionary *helper = signing_information(own);
        NSString *name = sender[(__bridge NSString *)kSecCodeInfoIdentifier];
        NSArray<NSData *> *theirs = certificate_data(sender);
        NSArray<NSData *> *ours = certificate_data(helper);
        trusted = [name isKindOfClass:NSString.class] && [name isEqualToString:@(identifier)] && theirs && ours && [theirs isEqualToArray:ours];
    }
    if (own) CFRelease(own);
    CFRelease(guest);
    return trusted;
}

static void serve_peer(xpc_connection_t peer, bbn_fan_server server, uint64_t number) {
    xpc_connection_set_target_queue(peer, hardware_queue());
    xpc_connection_set_event_handler(peer, ^(xpc_object_t event) {
        xpc_type_t type = xpc_get_type(event);
        if (type == XPC_TYPE_ERROR) {
            // Interrupted or invalid: either way this client is gone.
            server.closed(server.context, number);
            if (event != XPC_ERROR_CONNECTION_INVALID) xpc_connection_cancel(peer);
            return;
        }
        if (type != XPC_TYPE_DICTIONARY) return;
        xpc_object_t reply = xpc_dictionary_create_reply(event);
        if (!reply) return;
        int64_t operation = xpc_dictionary_get_int64(event, "op");
        char *error = NULL;
        if (xpc_dictionary_get_value(event, "op") == NULL || operation < 0 || operation > 3) {
            error = strdup("Unknown request.");
        } else {
            error = server.handle(server.context, number, (int)operation, xpc_dictionary_get_int64(event, "fan"), xpc_dictionary_get_int64(event, "rpm"));
        }
        if (error) {
            xpc_dictionary_set_string(reply, "error", error);
            free(error);
        }
        xpc_connection_send_message(peer, reply);
    });
    xpc_connection_resume(peer);
}

// Listens on a launchd service, or anonymously when `service` is NULL (a test, which also
// passes `trust_any`: its client is this very process, signed with nothing).
void *bbn_fan_listen(const char *service, const bbn_fan_server *callbacks, const char *identifier, int trust_any) {
    bbn_fan_server server = *callbacks;
    NSString *wanted = identifier ? @(identifier) : nil;
    bool anonymous = service == NULL;
    xpc_connection_t listener = anonymous ? xpc_connection_create(NULL, hardware_queue())
                                          : xpc_connection_create_mach_service(service, hardware_queue(), XPC_CONNECTION_MACH_SERVICE_LISTENER);
    if (!listener) return NULL;
    static uint64_t next = 0;
    xpc_connection_set_event_handler(listener, ^(xpc_object_t event) {
        if (xpc_get_type(event) != XPC_TYPE_CONNECTION) return;
        xpc_connection_t peer = (xpc_connection_t)event;
        bool trusted = (anonymous && trust_any) || (wanted && peer_is_the_app(peer, wanted.UTF8String));
        uint64_t number = ++next;
        if (!trusted || !server.accept(server.context, number)) {
            // A handler is required before a connection can be cancelled.
            xpc_connection_set_event_handler(peer, ^(xpc_object_t ignored) { (void)ignored; });
            xpc_connection_resume(peer);
            xpc_connection_cancel(peer);
            return;
        }
        serve_peer(peer, server, number);
    });
    xpc_connection_resume(listener);
    return (__bridge_retained void *)listener;
}

void bbn_fan_listener_cancel(void *listener) {
    if (!listener) return;
    xpc_connection_t connection = (__bridge_transfer xpc_connection_t)listener;
    xpc_connection_cancel(connection);
}

// The helper's own look at its lease and at thermal pressure.
void bbn_fan_start_clock(const bbn_fan_server *callbacks, double seconds) {
    bbn_fan_server server = *callbacks;
    static dispatch_source_t timer;
    timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, hardware_queue());
    uint64_t interval = (uint64_t)(seconds * NSEC_PER_SEC);
    dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, (int64_t)interval), interval, NSEC_PER_SEC);
    dispatch_source_set_event_handler(timer, ^{ server.tick(server.context); });
    dispatch_resume(timer);
}

static io_connect_t power_connection = 0;
static bbn_fan_server power_server;

static void power_changed(void *context, io_service_t service, natural_t message, void *argument) {
    (void)context;
    (void)service;
    if (message == kIOMessageSystemWillSleep) {
        // Already on the hardware queue: whatever is held goes back before sleep is allowed.
        power_server.will_sleep(power_server.context);
        IOAllowPowerChange(power_connection, (long)argument);
    } else if (message == kIOMessageCanSystemSleep) {
        IOAllowPowerChange(power_connection, (long)argument);
    }
}

// Whether the process now hears the Mac going to sleep. Without it no fan is taken.
int bbn_fan_hear_sleep(const bbn_fan_server *callbacks) {
    power_server = *callbacks;
    IONotificationPortRef port = NULL;
    static io_object_t notifier = 0;
    power_connection = IORegisterForSystemPower(NULL, &port, power_changed, &notifier);
    if (power_connection == 0 || port == NULL) return 0;
    IONotificationPortSetDispatchQueue(port, hardware_queue());
    return 1;
}

void bbn_fan_run_forever(void) { dispatch_main(); }

// MARK: The app's end

@interface BBNFanClient : NSObject
@property(nonatomic) xpc_connection_t connection;
@end
@implementation BBNFanClient
@end

static void *client_for(xpc_connection_t connection) {
    if (!connection) return NULL;
    xpc_connection_set_event_handler(connection, ^(xpc_object_t event) { (void)event; });
    xpc_connection_resume(connection);
    BBNFanClient *client = [BBNFanClient new];
    client.connection = connection;
    return (__bridge_retained void *)client;
}

void *bbn_fan_connect(const char *service) {
    return client_for(xpc_connection_create_mach_service(service, NULL, XPC_CONNECTION_MACH_SERVICE_PRIVILEGED));
}

// A client of an anonymous listener in this process: a test's.
void *bbn_fan_connect_listener(void *listener) {
    xpc_endpoint_t endpoint = xpc_endpoint_create((__bridge xpc_connection_t)listener);
    return client_for(xpc_connection_create_from_endpoint(endpoint));
}

// 0 done, 1 the helper said no (its words in `message`), 2 no answer (why, in `message`).
int bbn_fan_send(void *handle, int operation, int64_t fan, int64_t rpm, double timeout, char **message) {
    *message = NULL;
    BBNFanClient *client = (__bridge BBNFanClient *)handle;
    xpc_object_t request = xpc_dictionary_create(NULL, NULL, 0);
    xpc_dictionary_set_int64(request, "op", operation);
    xpc_dictionary_set_int64(request, "fan", fan);
    xpc_dictionary_set_int64(request, "rpm", rpm);
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    // The reply and the timeout race; the block owns what it writes to.
    NSMutableDictionary *answer = [NSMutableDictionary dictionary];
    xpc_connection_send_message_with_reply(client.connection, request, dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^(xpc_object_t reply) {
        @synchronized(answer) {
            if (xpc_get_type(reply) == XPC_TYPE_ERROR) {
                const char *why = xpc_dictionary_get_string(reply, XPC_ERROR_KEY_DESCRIPTION);
                answer[@"failed"] = why ? @(why) : @"The fan helper is unavailable.";
            } else {
                const char *error = xpc_dictionary_get_string(reply, "error");
                if (error) answer[@"rejected"] = @(error);
            }
            answer[@"answered"] = @YES;
        }
        dispatch_semaphore_signal(done);
    });
    long late = dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(timeout * NSEC_PER_SEC)));
    @synchronized(answer) {
        if (late != 0 && !answer[@"answered"]) {
            *message = strdup("The fan helper did not respond.");
            return 2;
        }
        NSString *failed = answer[@"failed"];
        NSString *rejected = answer[@"rejected"];
        if (failed) {
            *message = strdup(failed.UTF8String);
            return 2;
        }
        if (rejected) {
            *message = strdup(rejected.UTF8String);
            return 1;
        }
    }
    return 0;
}

void bbn_fan_disconnect(void *handle) {
    if (!handle) return;
    BBNFanClient *client = (__bridge_transfer BBNFanClient *)handle;
    xpc_connection_cancel(client.connection);
}

void bbn_fan_free(char *text) { free(text); }

// MARK: Registration

static bool this_is_the_app(const char *identifier) { return [NSBundle.mainBundle.bundleIdentifier isEqualToString:@(identifier)]; }

// -1 when this copy of the app cannot use fan control at all; else macOS's own status:
// 0 not registered, 1 enabled, 2 requires approval, 3 not found. Blocks on the registration daemon.
int bbn_fan_service_status(const char *plist, const char *identifier) {
    if (!this_is_the_app(identifier)) return -1;
    if (@available(macOS 13.0, *)) {
        return (int)[SMAppService daemonServiceWithPlistName:@(plist)].status;
    }
    return -1;
}

// NULL for success, else what to show.
char *bbn_fan_service_register(const char *plist, const char *identifier) {
    if (!this_is_the_app(identifier)) return strdup("This build cannot install fan control.");
    if (@available(macOS 13.0, *)) {
        NSError *error = nil;
        if ([[SMAppService daemonServiceWithPlistName:@(plist)] registerAndReturnError:&error]) return NULL;
        return strdup((error.localizedDescription ?: @"macOS did not register the fan helper.").UTF8String);
    }
    return strdup("Fan control needs macOS 13 or later.");
}

char *bbn_fan_service_unregister(const char *plist, const char *identifier) {
    if (!this_is_the_app(identifier)) return strdup("This build cannot remove fan control.");
    if (@available(macOS 13.0, *)) {
        NSError *error = nil;
        if ([[SMAppService daemonServiceWithPlistName:@(plist)] unregisterAndReturnError:&error]) return NULL;
        return strdup((error.localizedDescription ?: @"macOS did not remove the fan helper.").UTF8String);
    }
    return strdup("Fan control needs macOS 13 or later.");
}

// System Settings → General → Login Items & Extensions, where a helper is allowed.
void bbn_fan_open_approval(void) {
    if (@available(macOS 13.0, *)) {
        [SMAppService openSystemSettingsLoginItems];
    }
}
