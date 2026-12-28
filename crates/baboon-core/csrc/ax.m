// Other applications' windows through the Accessibility API, and the few AppKit facts that go
// with them (which processes are an app, which is in front, the screens). A thin layer: every
// decision is made in Rust (src/windows.rs); this file only asks and tells.
//
// Elements cross the boundary as retained AXUIElementRefs (void *); whoever receives one
// releases it with bbn_ax_release. Strings are malloc'd UTF-8, freed by the caller.

#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

static CFStringRef bbn_cfstr(const char *text) {
    return CFStringCreateWithCString(kCFAllocatorDefault, text, kCFStringEncodingUTF8);
}

int bbn_ax_trusted(void) { return AXIsProcessTrusted() ? 1 : 0; }

void *bbn_ax_application(int pid) {
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    // An app that is busy (Electron can take seconds) must not hold the caller for the default
    // six seconds per call.
    if (app) AXUIElementSetMessagingTimeout(app, 2.0);
    return (void *)app;
}

void *bbn_ax_retain(void *element) { return element ? (void *)CFRetain((CFTypeRef)element) : NULL; }
void bbn_ax_release(void *element) { if (element) CFRelease((CFTypeRef)element); }
int bbn_ax_equal(void *a, void *b) { return a && b && CFEqual((CFTypeRef)a, (CFTypeRef)b) ? 1 : 0; }

// The elements of a list attribute (AXWindows, AXChildren): how many were written to `out`.
int bbn_ax_elements(void *element, const char *attribute, void **out, int max) {
    CFStringRef name = bbn_cfstr(attribute);
    CFTypeRef value = NULL;
    AXError error = AXUIElementCopyAttributeValue((AXUIElementRef)element, name, &value);
    CFRelease(name);
    if (error != kAXErrorSuccess || !value) return 0;
    int count = 0;
    if (CFGetTypeID(value) == CFArrayGetTypeID()) {
        CFArrayRef list = (CFArrayRef)value;
        for (CFIndex i = 0; i < CFArrayGetCount(list) && count < max; i++) {
            CFTypeRef item = CFArrayGetValueAtIndex(list, i);
            if (item && CFGetTypeID(item) == AXUIElementGetTypeID()) out[count++] = (void *)CFRetain(item);
        }
    }
    CFRelease(value);
    return count;
}

// An attribute that is itself an element (AXCloseButton, AXFocusedWindow, AXMenuBar), or NULL.
void *bbn_ax_element(void *element, const char *attribute) {
    CFStringRef name = bbn_cfstr(attribute);
    CFTypeRef value = NULL;
    AXError error = AXUIElementCopyAttributeValue((AXUIElementRef)element, name, &value);
    CFRelease(name);
    if (error != kAXErrorSuccess || !value) return NULL;
    if (CFGetTypeID(value) != AXUIElementGetTypeID()) { CFRelease(value); return NULL; }
    return (void *)value;
}

char *bbn_ax_string(void *element, const char *attribute) {
    CFStringRef name = bbn_cfstr(attribute);
    CFTypeRef value = NULL;
    AXError error = AXUIElementCopyAttributeValue((AXUIElementRef)element, name, &value);
    CFRelease(name);
    if (error != kAXErrorSuccess || !value) return NULL;
    char *out = NULL;
    if (CFGetTypeID(value) == CFStringGetTypeID()) {
        const char *text = [(__bridge NSString *)value UTF8String];
        if (text) out = strdup(text);
    }
    CFRelease(value);
    return out;
}

int bbn_ax_bool(void *element, const char *attribute) {
    CFStringRef name = bbn_cfstr(attribute);
    CFTypeRef value = NULL;
    AXError error = AXUIElementCopyAttributeValue((AXUIElementRef)element, name, &value);
    CFRelease(name);
    if (error != kAXErrorSuccess || !value) return 0;
    int out = CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue((CFBooleanRef)value) ? 1 : 0;
    CFRelease(value);
    return out;
}

int bbn_ax_set_bool(void *element, const char *attribute, int value) {
    CFStringRef name = bbn_cfstr(attribute);
    AXError error = AXUIElementSetAttributeValue((AXUIElementRef)element, name, value ? kCFBooleanTrue : kCFBooleanFalse);
    CFRelease(name);
    return error == kAXErrorSuccess ? 1 : 0;
}

int bbn_ax_action(void *element, const char *action) {
    CFStringRef name = bbn_cfstr(action);
    AXError error = AXUIElementPerformAction((AXUIElementRef)element, name);
    CFRelease(name);
    return error == kAXErrorSuccess ? 1 : 0;
}

// Position and size, top-left origin: x, y, width, height. 1 when both were read.
int bbn_ax_frame(void *element, double out[4]) {
    CFTypeRef position = NULL, size = NULL;
    CGPoint point = CGPointZero;
    CGSize extent = CGSizeZero;
    int ok = 1;
    if (AXUIElementCopyAttributeValue((AXUIElementRef)element, kAXPositionAttribute, &position) == kAXErrorSuccess && position
        && CFGetTypeID(position) == AXValueGetTypeID()) {
        AXValueGetValue((AXValueRef)position, kAXValueTypeCGPoint, &point);
    } else { ok = 0; }
    if (AXUIElementCopyAttributeValue((AXUIElementRef)element, kAXSizeAttribute, &size) == kAXErrorSuccess && size
        && CFGetTypeID(size) == AXValueGetTypeID()) {
        AXValueGetValue((AXValueRef)size, kAXValueTypeCGSize, &extent);
    } else { ok = 0; }
    if (position) CFRelease(position);
    if (size) CFRelease(size);
    out[0] = point.x; out[1] = point.y; out[2] = extent.width; out[3] = extent.height;
    return ok;
}

void bbn_ax_set_frame(void *element, double x, double y, double width, double height) {
    CGPoint origin = CGPointMake(x, y);
    CGSize dimensions = CGSizeMake(width, height);
    AXValueRef position = AXValueCreate(kAXValueTypeCGPoint, &origin);
    AXValueRef extent = AXValueCreate(kAXValueTypeCGSize, &dimensions);
    if (position && extent) {
        AXUIElementSetAttributeValue((AXUIElementRef)element, kAXPositionAttribute, position);
        AXUIElementSetAttributeValue((AXUIElementRef)element, kAXSizeAttribute, extent);
        // The window may clamp the position until its size is known: set it once more.
        AXUIElementSetAttributeValue((AXUIElementRef)element, kAXPositionAttribute, position);
    }
    if (position) CFRelease(position);
    if (extent) CFRelease(extent);
}

// Every screen, eight numbers each in AppKit's bottom-left coordinates: the frame (x, y, width,
// height), then the visible frame — menu bar and Dock excluded. The first is the primary one.
int bbn_screens(double *out, int max) {
    @autoreleasepool {
        int count = 0;
        for (NSScreen *screen in [NSScreen screens]) {
            if (count >= max) break;
            NSRect frame = screen.frame, visible = screen.visibleFrame;
            double *row = out + count * 8;
            row[0] = frame.origin.x; row[1] = frame.origin.y; row[2] = frame.size.width; row[3] = frame.size.height;
            row[4] = visible.origin.x; row[5] = visible.origin.y; row[6] = visible.size.width; row[7] = visible.size.height;
            count++;
        }
        return count;
    }
}

// The processes that are the app at `bundle_path`: by its bundle identifier, else by where it is.
int bbn_running_pids(const char *bundle_path, int *out, int max) {
    @autoreleasepool {
        NSURL *url = [[NSURL fileURLWithPath:[NSString stringWithUTF8String:bundle_path]] URLByStandardizingPath];
        NSString *identifier = [[NSBundle bundleWithURL:url] bundleIdentifier];
        NSArray<NSRunningApplication *> *apps = identifier ? [NSRunningApplication runningApplicationsWithBundleIdentifier:identifier] : @[];
        if (apps.count == 0) {
            NSMutableArray *found = [NSMutableArray array];
            for (NSRunningApplication *app in [[NSWorkspace sharedWorkspace] runningApplications]) {
                if ([[app.bundleURL URLByStandardizingPath] isEqual:url]) [found addObject:app];
            }
            apps = found;
        }
        int count = 0;
        for (NSRunningApplication *app in apps) {
            if (count >= max) break;
            out[count++] = app.processIdentifier;
        }
        return count;
    }
}

int bbn_running_pids_of_bundle(const char *identifier, int *out, int max) {
    @autoreleasepool {
        int count = 0;
        for (NSRunningApplication *app in [NSRunningApplication runningApplicationsWithBundleIdentifier:[NSString stringWithUTF8String:identifier]]) {
            if (count >= max) break;
            out[count++] = app.processIdentifier;
        }
        return count;
    }
}

int bbn_activate(int pid) {
    @autoreleasepool {
        return [[NSRunningApplication runningApplicationWithProcessIdentifier:pid] activateWithOptions:0] ? 1 : 0;
    }
}

int bbn_frontmost_pid(void) {
    @autoreleasepool {
        NSRunningApplication *app = [[NSWorkspace sharedWorkspace] frontmostApplication];
        return app ? app.processIdentifier : -1;
    }
}

// A key press and release, posted to one process.
void bbn_keystroke(int pid, int key, unsigned long long flags) {
    CGEventSourceRef source = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
    CGEventRef down = CGEventCreateKeyboardEvent(source, (CGKeyCode)key, true);
    CGEventRef up = CGEventCreateKeyboardEvent(source, (CGKeyCode)key, false);
    if (down && up) {
        CGEventSetFlags(down, (CGEventFlags)flags);
        CGEventSetFlags(up, (CGEventFlags)flags);
        CGEventPostToPid(pid, down);
        CGEventPostToPid(pid, up);
    }
    if (down) CFRelease(down);
    if (up) CFRelease(up);
    if (source) CFRelease(source);
}

// Where the application with this bundle identifier is installed, or NULL. A LaunchServices
// lookup: not something to ask on every draw.
char *bbn_app_path(const char *identifier) {
    @autoreleasepool {
        NSURL *url = [[NSWorkspace sharedWorkspace] URLForApplicationWithBundleIdentifier:[NSString stringWithUTF8String:identifier]];
        const char *path = url.path.UTF8String;
        return path ? strdup(path) : NULL;
    }
}

// MARK: Docked apps: the window server, what apps do on their own, and this app's own window

// The on-screen windows, frontmost first: number, owner, layer and bounds (x, y, w, h each).
int bbn_window_list(unsigned int *numbers, int *pids, int *layers, double *bounds, int max) {
    @autoreleasepool {
        CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID);
        if (!list) return 0;
        int count = 0;
        for (CFIndex i = 0; i < CFArrayGetCount(list) && count < max; i++) {
            NSDictionary *entry = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
            NSNumber *number = entry[(__bridge NSString *)kCGWindowNumber];
            NSNumber *pid = entry[(__bridge NSString *)kCGWindowOwnerPID];
            NSNumber *layer = entry[(__bridge NSString *)kCGWindowLayer];
            CGRect rect;
            if (!number || !pid || !layer) continue;
            if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)entry[(__bridge NSString *)kCGWindowBounds], &rect)) continue;
            numbers[count] = number.unsignedIntValue;
            pids[count] = pid.intValue;
            layers[count] = layer.intValue;
            bounds[count * 4] = rect.origin.x;
            bounds[count * 4 + 1] = rect.origin.y;
            bounds[count * 4 + 2] = rect.size.width;
            bounds[count * 4 + 3] = rect.size.height;
            count++;
        }
        CFRelease(list);
        return count;
    }
}

// One callback for everything a docked app and the system report: the kind (activated 0,
// terminated 1, launched 2, hidden 3, unhidden 4, window destroyed 5, created 6, moved 7,
// resized 8) and the process. It is called on the main thread.
typedef void (*bbn_event_fn)(int kind, int pid);
static bbn_event_fn bbn_events = NULL;

void bbn_events_install(bbn_event_fn callback) {
    static dispatch_once_t once;
    bbn_events = callback;
    dispatch_once(&once, ^{
        NSNotificationCenter *center = [[NSWorkspace sharedWorkspace] notificationCenter];
        NSArray<NSNotificationName> *names = @[
            NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
            NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidHideApplicationNotification,
            NSWorkspaceDidUnhideApplicationNotification
        ];
        for (int kind = 0; kind < (int)names.count; kind++) {
            int each = kind;
            [center addObserverForName:names[kind] object:nil queue:[NSOperationQueue mainQueue] usingBlock:^(NSNotification *note) {
                NSRunningApplication *app = note.userInfo[NSWorkspaceApplicationKey];
                if (app && bbn_events) bbn_events(each, app.processIdentifier);
            }];
        }
    });
}

static void bbn_ax_callback(AXObserverRef observer, AXUIElementRef element, CFStringRef name, void *refcon) {
    (void)observer;
    (void)element;
    int pid = (int)(intptr_t)refcon;
    int kind = -1;
    if (CFEqual(name, kAXUIElementDestroyedNotification)) kind = 5;
    else if (CFEqual(name, kAXWindowCreatedNotification)) kind = 6;
    else if (CFEqual(name, kAXWindowMovedNotification)) kind = 7;
    else if (CFEqual(name, kAXWindowResizedNotification)) kind = 8;
    if (kind >= 0 && bbn_events) bbn_events(kind, pid);
}

// Hears a process open a window, and its docked window (when there is one) close, move or
// resize; the callbacks arrive on the main run loop. Released with bbn_ax_unobserve.
void *bbn_ax_observe(int pid, void *window) {
    AXObserverRef observer = NULL;
    if (AXObserverCreate(pid, bbn_ax_callback, &observer) != kAXErrorSuccess || !observer) return NULL;
    void *refcon = (void *)(intptr_t)pid;
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    AXObserverAddNotification(observer, app, kAXWindowCreatedNotification, refcon);
    CFRelease(app);
    if (window) {
        CFStringRef names[] = {kAXUIElementDestroyedNotification, kAXWindowMovedNotification, kAXWindowResizedNotification};
        for (int i = 0; i < 3; i++) AXObserverAddNotification(observer, (AXUIElementRef)window, names[i], refcon);
    }
    CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), kCFRunLoopCommonModes);
    return (void *)observer;
}

void bbn_ax_unobserve(void *observer) {
    if (!observer) return;
    CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource((AXObserverRef)observer), kCFRunLoopCommonModes);
    CFRelease((CFTypeRef)observer);
}

// Launches the app at `path`, bringing it forward or not; the new process, or -1 with the
// reason in `error` (malloc'd). Waits for the launch: never call it on the main thread.
int bbn_open_app(const char *path, int activates, char **error) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
        NSWorkspaceOpenConfiguration *configuration = [NSWorkspaceOpenConfiguration configuration];
        configuration.activates = activates ? YES : NO;
        __block int pid = -1;
        __block NSString *message = nil;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [[NSWorkspace sharedWorkspace] openApplicationAtURL:url configuration:configuration
                                          completionHandler:^(NSRunningApplication *app, NSError *failure) {
            if (app) pid = app.processIdentifier;
            else message = failure.localizedDescription ?: @"The app did not start.";
            dispatch_semaphore_signal(done);
        }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC)) != 0) message = @"The app took too long to start.";
        if (pid < 0 && error) *error = strdup((message ?: @"The app did not start.").UTF8String);
        return pid;
    }
}

int bbn_app_hidden(int pid) {
    @autoreleasepool { return [NSRunningApplication runningApplicationWithProcessIdentifier:pid].hidden ? 1 : 0; }
}

int bbn_app_unhide(int pid) {
    @autoreleasepool { return [[NSRunningApplication runningApplicationWithProcessIdentifier:pid] unhide] ? 1 : 0; }
}

int bbn_app_active(int pid) {
    @autoreleasepool { return [NSRunningApplication runningApplicationWithProcessIdentifier:pid].active ? 1 : 0; }
}

// Whether the process is still running.
int bbn_app_alive(int pid) {
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        return app && !app.terminated ? 1 : 0;
    }
}

int bbn_self_active(void) { return [NSApp isActive] ? 1 : 0; }

void bbn_activate_self(void) {
    [NSApp activateIgnoringOtherApps:YES];
}

// Hands the activation to a docked app: from this app while it is active, as the system
// intends; while some other app is in charge, this app takes the activation first and hands it
// on, which is allowed too. Main thread.
void bbn_hand_activation(int pid) {
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (!app) return;
        if (![NSApp isActive]) [NSApp activateIgnoringOtherApps:YES];
        BOOL handed = NO;
        if (@available(macOS 14.0, *)) handed = [app activateFromApplication:[NSRunningApplication currentApplication] options:0];
        if (!handed) [app activateWithOptions:0];
    }
}

// This app's window holding `view`: its window-server number, and ordering it — above (1) or
// below (0) another app's window by number, or to the front regardless (2). Main thread.
int bbn_view_window_number(void *view) {
    NSWindow *window = [(__bridge NSView *)view window];
    return window ? (int)window.windowNumber : -1;
}

void bbn_view_window_order(void *view, int mode, int relative) {
    NSWindow *window = [(__bridge NSView *)view window];
    if (!window) return;
    if (mode == 2) [window orderFrontRegardless];
    else [window orderWindow:(mode == 1 ? NSWindowAbove : NSWindowBelow) relativeTo:relative];
}

// Asks for the Accessibility permission with the system's own prompt; whether it is granted.
int bbn_ax_ask_trust(void) {
    NSDictionary *options = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES};
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options) ? 1 : 0;
}

// The window to dock: the app's main window if it has one, else its focused one, else the first
// ordinary window that is not minimized. Retained, or NULL while it has none.
void *bbn_ax_dock_window(int pid) {
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    if (!app) return NULL;
    AXUIElementSetMessagingTimeout(app, 1.0);
    CFTypeRef value = NULL;
    void *found = NULL;
    if (AXUIElementCopyAttributeValue(app, kAXWindowsAttribute, &value) == kAXErrorSuccess && value && CFGetTypeID(value) == CFArrayGetTypeID()) {
        CFArrayRef list = (CFArrayRef)value;
        CFMutableArrayRef ordinary = CFArrayCreateMutable(kCFAllocatorDefault, 0, &kCFTypeArrayCallBacks);
        for (CFIndex i = 0; i < CFArrayGetCount(list); i++) {
            AXUIElementRef window = (AXUIElementRef)CFArrayGetValueAtIndex(list, i);
            CFTypeRef subrole = NULL, minimized = NULL;
            BOOL standard = AXUIElementCopyAttributeValue(window, kAXSubroleAttribute, &subrole) == kAXErrorSuccess && subrole
                && CFGetTypeID(subrole) == CFStringGetTypeID() && CFEqual(subrole, kAXStandardWindowSubrole);
            BOOL small = AXUIElementCopyAttributeValue(window, kAXMinimizedAttribute, &minimized) == kAXErrorSuccess && minimized
                && CFGetTypeID(minimized) == CFBooleanGetTypeID() && CFBooleanGetValue(minimized);
            if (subrole) CFRelease(subrole);
            if (minimized) CFRelease(minimized);
            if (standard && !small) CFArrayAppendValue(ordinary, window);
        }
        for (CFIndex i = 0; i < CFArrayGetCount(ordinary) && !found; i++) {
            AXUIElementRef window = (AXUIElementRef)CFArrayGetValueAtIndex(ordinary, i);
            CFTypeRef main = NULL;
            if (AXUIElementCopyAttributeValue(window, kAXMainAttribute, &main) == kAXErrorSuccess && main
                && CFGetTypeID(main) == CFBooleanGetTypeID() && CFBooleanGetValue(main)) found = (void *)CFRetain(window);
            if (main) CFRelease(main);
        }
        if (!found) {
            CFTypeRef focused = NULL;
            if (AXUIElementCopyAttributeValue(app, kAXFocusedWindowAttribute, &focused) == kAXErrorSuccess && focused) {
                for (CFIndex i = 0; i < CFArrayGetCount(ordinary) && !found; i++)
                    if (CFEqual(CFArrayGetValueAtIndex(ordinary, i), focused)) found = (void *)CFRetain(focused);
                CFRelease(focused);
            }
        }
        if (!found && CFArrayGetCount(ordinary) > 0) found = (void *)CFRetain(CFArrayGetValueAtIndex(ordinary, 0));
        CFRelease(ordinary);
    }
    if (value) CFRelease(value);
    CFRelease(app);
    return found;
}

// The frame of the window holding `view` in Accessibility coordinates (top left of the primary
// display, y down), into out[4]; 0 without a window. Main thread.
int bbn_view_window_screen_frame(void *view, double *out) {
    NSWindow *window = [(__bridge NSView *)view window];
    NSScreen *primary = [NSScreen screens].firstObject;
    if (!window || !primary) return 0;
    NSRect frame = window.frame;
    out[0] = frame.origin.x;
    out[1] = primary.frame.size.height - (frame.origin.y + frame.size.height);
    out[2] = frame.size.width;
    out[3] = frame.size.height;
    return 1;
}

// The title bar AppKit draws, dark or light whatever the system is: the page under it is the
// theme's. Main thread.
void bbn_view_window_dark(void *view, int dark) {
    NSWindow *window = [(__bridge NSView *)view window];
    window.appearance = [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
}

// A window that draws over everything and lets every click through to what is under it.
void bbn_view_window_pass_through(void *view) {
    NSWindow *window = [(__bridge NSView *)view window];
    if (!window) return;
    window.ignoresMouseEvents = YES;
    window.hasShadow = NO;
    window.opaque = NO;
    window.backgroundColor = [NSColor clearColor];
    window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorTransient | NSWindowCollectionBehaviorIgnoresCycle;
}
