// Finder asks for the bytes after accepting the drop, including the final filename.
#import <AppKit/AppKit.h>

extern char *unizip_write_promise(void *context, size_t index, const char *destination);
extern void unizip_free_drag_error(char *error);
extern void unizip_release_drag(void *context);

@interface UniZipPromiseSource : NSObject <NSFilePromiseProviderDelegate, NSDraggingSource>
@property(nonatomic) void *context;
@property(nonatomic, strong) NSOperationQueue *queue;
@end

@implementation UniZipPromiseSource
- (void)dealloc { unizip_release_drag(_context); }
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context == NSDraggingContextOutsideApplication ? NSDragOperationCopy : NSDragOperationNone;
}
- (NSString *)filePromiseProvider:(NSFilePromiseProvider *)provider fileNameForType:(NSString *)type {
    return provider.userInfo[@"name"];
}
- (NSOperationQueue *)operationQueueForFilePromiseProvider:(NSFilePromiseProvider *)provider {
    return self.queue;
}
- (void)filePromiseProvider:(NSFilePromiseProvider *)provider writePromiseToURL:(NSURL *)url
          completionHandler:(void (^)(NSError *))completion {
    char *message = unizip_write_promise(self.context,
        [provider.userInfo[@"index"] unsignedIntegerValue], url.fileSystemRepresentation);
    NSError *error = nil;
    if (message) {
        error = [NSError errorWithDomain:@"app.unizip.drag" code:1
            userInfo:@{NSLocalizedDescriptionKey: @(message)}];
        unizip_free_drag_error(message);
    }
    completion(error);
}
@end

bool unizip_begin_drag(NSView *view, void *context, const char *itemsJSON) {
    UniZipPromiseSource *source = [UniZipPromiseSource new];
    source.context = context; // Owns the Rust session, including on early return.
    if (!(NSEvent.pressedMouseButtons & 1) || !view.window) return false;
    NSPoint location = view.window.mouseLocationOutsideOfEventStream;
    NSEvent *event = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDragged location:location
        modifierFlags:NSEvent.modifierFlags timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:view.window.windowNumber context:nil eventNumber:0 clickCount:1 pressure:1];
    NSArray *items = [NSJSONSerialization JSONObjectWithData:[@(itemsJSON) dataUsingEncoding:NSUTF8StringEncoding]
        options:0 error:NULL];
    source.queue = [NSOperationQueue new];
    source.queue.maxConcurrentOperationCount = 1;
    NSMutableArray *dragItems = [NSMutableArray new];
    NSPoint origin = [view convertPoint:location fromView:nil];
    for (NSDictionary *item in items) {
        NSString *name = item[@"name"];
        BOOL folder = [item[@"directory"] boolValue];
        NSString *type = folder ? @"public.folder" : @"public.data";
        NSFilePromiseProvider *promise = [[NSFilePromiseProvider alloc] initWithFileType:type delegate:source];
        promise.userInfo = @{@"source":source, @"index":@(dragItems.count), @"name":name};
        NSDraggingItem *drag = [[NSDraggingItem alloc] initWithPasteboardWriter:promise];
        NSImage *icon = [NSImage imageNamed:(folder ? NSImageNameFolder : NSImageNameMultipleDocuments)];
        [drag setDraggingFrame:NSMakeRect(origin.x-16, origin.y-16, 32, 32) contents:icon];
        [dragItems addObject:drag];
    }
    if (!event || !dragItems.count) return false;
    [view beginDraggingSessionWithItems:dragItems event:event source:source];
    return true;
}
