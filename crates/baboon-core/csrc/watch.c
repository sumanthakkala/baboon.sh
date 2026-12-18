// A file-system event stream on its own serial queue, handed to Rust as C strings.
// Only what the worktree watcher needs: start on some paths, stop, and nothing else.
#include <CoreServices/CoreServices.h>
#include <dispatch/dispatch.h>
#include <stdlib.h>

typedef void (*baboon_watch_callback)(void *info, size_t count, const char *const *paths, const uint32_t *flags);

struct baboon_watch {
    FSEventStreamRef stream;
    dispatch_queue_t queue;
    baboon_watch_callback callback;
    void *info;
};

static void baboon_watch_events(ConstFSEventStreamRef stream, void *context, size_t count, void *paths,
                                const FSEventStreamEventFlags flags[], const FSEventStreamEventId ids[]) {
    (void)stream;
    (void)ids;
    struct baboon_watch *watch = context;
    // Without the CF-types flag the paths are a C array of C strings.
    watch->callback(watch->info, count, (const char *const *)paths, flags);
}

struct baboon_watch *baboon_watch_start(const char *const *paths, size_t count, baboon_watch_callback callback, void *info) {
    CFMutableArrayRef array = CFArrayCreateMutable(NULL, (CFIndex)count, &kCFTypeArrayCallBacks);
    if (!array) return NULL;
    for (size_t i = 0; i < count; i++) {
        CFStringRef path = CFStringCreateWithFileSystemRepresentation(NULL, paths[i]);
        if (path) {
            CFArrayAppendValue(array, path);
            CFRelease(path);
        }
    }
    struct baboon_watch *watch = calloc(1, sizeof *watch);
    if (!watch || CFArrayGetCount(array) == 0) {
        CFRelease(array);
        free(watch);
        return NULL;
    }
    watch->callback = callback;
    watch->info = info;
    FSEventStreamContext context = {0, watch, NULL, NULL, NULL};
    watch->stream = FSEventStreamCreate(NULL, baboon_watch_events, &context, array, kFSEventStreamEventIdSinceNow, 0.3,
                                        kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer);
    CFRelease(array);
    if (!watch->stream) {
        free(watch);
        return NULL;
    }
    watch->queue = dispatch_queue_create("sh.baboon.app.worktree-watcher", DISPATCH_QUEUE_SERIAL);
    FSEventStreamSetDispatchQueue(watch->stream, watch->queue);
    if (!FSEventStreamStart(watch->stream)) {
        FSEventStreamInvalidate(watch->stream);
        FSEventStreamRelease(watch->stream);
        dispatch_release(watch->queue);
        free(watch);
        return NULL;
    }
    return watch;
}

static void baboon_watch_drained(void *context) { (void)context; }

// Returns only after any callback still on the queue has run, so the caller may free `info`.
void baboon_watch_stop(struct baboon_watch *watch) {
    if (!watch) return;
    FSEventStreamStop(watch->stream);
    FSEventStreamInvalidate(watch->stream);
    FSEventStreamRelease(watch->stream);
    dispatch_sync_f(watch->queue, NULL, baboon_watch_drained);
    dispatch_release(watch->queue);
    free(watch);
}
