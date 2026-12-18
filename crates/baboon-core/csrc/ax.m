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
