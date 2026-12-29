#import <Cocoa/Cocoa.h>
#import <WebKit/WebKit.h>

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// Native macOS backend for ada-render: AppKit + WKWebView from the system, no GTK/WebKitGTK
// and no pkg-config. Every web view lives in a hidden, non-activating window with a
// non-persistent data store; failures are reported literally on stderr with status 1.

static const NSTimeInterval ADA_TIMEOUT_SECONDS = 15.0;

@interface WKWebViewConfiguration (AdaRenderPrinting)
// WebKit printing preference: keep CSS backgrounds in the printed PDF.
- (void)_setPrintsBackgrounds:(BOOL)printsBackgrounds;
@end

@interface NSPrintOperation (AdaRenderCancel)
// Cancel a running operation when the framework provides this selector.
- (void)cancel;
@end

@interface AdaRenderSession : NSObject <WKNavigationDelegate, WKUIDelegate>
@property (nonatomic, strong) WKWebView *webView;
@property (nonatomic, strong) NSWindow *window;
@property (nonatomic, copy) NSString *ruleDir;
@property (nonatomic, copy) NSURL *documentURL;
@property (nonatomic, assign) BOOL pdfMode;
@property (nonatomic, assign) BOOL loaded;
@property (nonatomic, assign) BOOL ready;
@property (nonatomic, assign) BOOL failed;
@property (nonatomic, assign) BOOL printDone;
@property (nonatomic, assign) BOOL printSuccess;
@property (nonatomic, copy) NSString *errorMessage;
- (void)failWithMessage:(NSString *)message;
- (void)printOperationDidRun:(NSPrintOperation *)printOperation
                     success:(BOOL)success
                 contextInfo:(void *)contextInfo;
@end

@implementation AdaRenderSession

- (void)failWithMessage:(NSString *)message
{
    if (!self.failed) {
        self.errorMessage = message.length > 0 ? message : @"WebKit failed";
    }
    self.failed = YES;
}

- (void)printOperationDidRun:(NSPrintOperation *)printOperation
                     success:(BOOL)success
                 contextInfo:(void *)contextInfo
{
    (void)printOperation;
    (void)contextInfo;
    if (!self.printDone) {
        self.printSuccess = success;
        self.printDone = YES;
    }
}

- (void)webView:(WKWebView *)webView
    decidePolicyForNavigationAction:(WKNavigationAction *)navigationAction
                    decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler
{
    (void)webView;
    NSURL *url = navigationAction.request.URL;
    NSString *scheme = url.scheme.lowercaseString ?: @"";
    BOOL blocked = [scheme isEqualToString:@"http"] || [scheme isEqualToString:@"https"];

    if (navigationAction.targetFrame == nil) {
        // New windows are never opened.
        decisionHandler(WKNavigationActionPolicyCancel);
        return;
    }
    if (!navigationAction.targetFrame.isMainFrame) {
        decisionHandler(blocked ? WKNavigationActionPolicyCancel : WKNavigationActionPolicyAllow);
        return;
    }
    if (blocked) {
        decisionHandler(WKNavigationActionPolicyCancel);
        if (!self.pdfMode) {
            [self failWithMessage:@"blocked network navigation to http(s)://"];
        }
        return;
    }
    BOOL isDocument = [scheme isEqualToString:@"file"]
        && [url.path isEqualToString:self.documentURL.path];
    if (isDocument || self.pdfMode) {
        decisionHandler(WKNavigationActionPolicyAllow);
        return;
    }
    decisionHandler(WKNavigationActionPolicyCancel);
    [self failWithMessage:@"the HTML navigated away during rendering"];
}

- (WKWebView *)webView:(WKWebView *)webView
    createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
               forNavigationAction:(WKNavigationAction *)navigationAction
                    windowFeatures:(WKWindowFeatures *)windowFeatures
{
    (void)webView;
    (void)configuration;
    (void)navigationAction;
    (void)windowFeatures;
    return nil;
}

- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation
{
    (void)webView;
    (void)navigation;
    self.loaded = YES;
}

- (void)webView:(WKWebView *)webView didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error
{
    (void)webView;
    (void)navigation;
    if (self.failed || error.code == NSURLErrorCancelled) {
        return;
    }
    [self failWithMessage:[NSString stringWithFormat:@"%@", error.localizedDescription ?: @"failed to load HTML"]];
}

- (void)webView:(WKWebView *)webView
    didFailProvisionalNavigation:(WKNavigation *)navigation
                       withError:(NSError *)error
{
    (void)webView;
    (void)navigation;
    if (self.failed || error.code == NSURLErrorCancelled) {
        return;
    }
    [self failWithMessage:[NSString stringWithFormat:@"%@", error.localizedDescription ?: @"failed to load HTML"]];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)webView
{
    (void)webView;
    [self failWithMessage:@"the WebKit web process terminated"];
}

- (void)webView:(WKWebView *)webView
    runJavaScriptAlertPanelWithMessage:(NSString *)message
                      initiatedByFrame:(WKFrameInfo *)frame
                     completionHandler:(void (^)(void))completionHandler
{
    (void)webView;
    (void)message;
    (void)frame;
    completionHandler();
}

@end

static void ada_pump_run_loop(NSTimeInterval interval);
static BOOL ada_remove_path_logging(NSString *path, int attempts, NSString *what);

static WKContentRuleList *ada_compile_rule(NSString *ruleDir, NSError **errorOut)
{
    NSString *identifier = @"ada-render-block-network";
    NSString *source = @"[{\"trigger\":{\"url-filter\":\"^https?://\"},\"action\":{\"type\":\"block\"}}]";
    WKContentRuleListStore *store = [WKContentRuleListStore storeWithURL:[NSURL fileURLWithPath:ruleDir]];
    __block WKContentRuleList *result = nil;
    __block NSError *compileError = nil;
    __block BOOL finished = NO;
    [store compileContentRuleListForIdentifier:identifier
                        encodedContentRuleList:source
                              completionHandler:^(WKContentRuleList *list, NSError *error) {
                                  result = list;
                                  compileError = error;
                                  finished = YES;
                              }];
    NSTimeInterval deadline = [NSDate timeIntervalSinceReferenceDate] + ADA_TIMEOUT_SECONDS;
    while (!finished && [NSDate timeIntervalSinceReferenceDate] < deadline) {
        [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode
                                 beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
    }
    if (!finished) {
        if (errorOut) {
            *errorOut = [NSError errorWithDomain:@"ada-render"
                                            code:1
                                        userInfo:@{
                                            NSLocalizedDescriptionKey :
                                                @"timed out preparing the WebKit content rule list (15 s)"
                                        }];
        }
        return nil;
    }
    if (result == nil) {
        if (errorOut) {
            *errorOut = compileError ?: [NSError errorWithDomain:@"ada-render"
                                                            code:1
                                                        userInfo:@{
                                                            NSLocalizedDescriptionKey :
                                                                @"WebKit did not create the content rule list"
                                                        }];
        }
        return nil;
    }
    return result;
}

static AdaRenderSession *ada_setup_session(NSString *htmlPath, uint32_t width, uint32_t height,
    BOOL pdfMode, uint32_t fps, NSString **errorOut)
{
    if (htmlPath.length == 0) {
        *errorOut = @"invalid HTML path";
        return nil;
    }
    NSFileManager *fm = [NSFileManager defaultManager];
    if (![fm fileExistsAtPath:htmlPath]) {
        *errorOut = [NSString stringWithFormat:@"cannot open HTML file %@", htmlPath];
        return nil;
    }

    NSString *ruleDir =
        [NSTemporaryDirectory() stringByAppendingPathComponent:
            [NSString stringWithFormat:@"ada-render-rules-%@", [[NSUUID UUID] UUIDString]]];
    NSError *ruleError = nil;
    if (![fm createDirectoryAtPath:ruleDir
        withIntermediateDirectories:NO
                         attributes:nil
                              error:&ruleError]) {
        *errorOut = [NSString stringWithFormat:@"cannot create temporary rule directory %@: %@",
                              ruleDir, ruleError.localizedDescription ?: @"unknown error"];
        return nil;
    }
    WKContentRuleList *ruleList = ada_compile_rule(ruleDir, &ruleError);
    if (ruleList == nil) {
        ada_remove_path_logging(ruleDir, 3, @"temporary rule directory");
        *errorOut = [NSString stringWithFormat:@"WebKit content rule list failed: %@",
                              ruleError.localizedDescription ?: @"unknown error"];
        return nil;
    }

    WKWebViewConfiguration *config = [[WKWebViewConfiguration alloc] init];
    config.websiteDataStore = [WKWebsiteDataStore nonPersistentDataStore];
    config.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    if (@available(macOS 11.0, *)) {
        config.defaultWebpagePreferences.allowsContentJavaScript = !pdfMode;
    } else {
        ada_remove_path_logging(ruleDir, 3, @"temporary rule directory");
        *errorOut = @"ada-render requires macOS 11 or newer for the WKWebView backend";
        return nil;
    }

    if (pdfMode) {
        // Keep CSS backgrounds in the printed PDF; the selector is the WebKit configuration
        // preference exposed by the system framework.
        if ([config respondsToSelector:@selector(_setPrintsBackgrounds:)]) {
            [config _setPrintsBackgrounds:YES];
        } else {
            ada_remove_path_logging(ruleDir, 3, @"temporary rule directory");
            *errorOut = @"WKWebViewConfiguration does not expose printing backgrounds";
            return nil;
        }
    } else {
        NSString *injected = [NSString stringWithFormat:@"window.__fps = %u;", fps];
        WKUserScript *script = [[WKUserScript alloc] initWithSource:injected
                                                       injectionTime:WKUserScriptInjectionTimeAtDocumentStart
                                                    forMainFrameOnly:YES];
        [config.userContentController addUserScript:script];
    }
    [config.userContentController addContentRuleList:ruleList];

    NSRect frame = NSMakeRect(0, 0, (CGFloat)width, (CGFloat)height);
    NSWindow *window = [[NSWindow alloc] initWithContentRect:frame
                                                   styleMask:NSWindowStyleMaskBorderless
                                                     backing:NSBackingStoreBuffered
                                                       defer:NO];
    window.releasedWhenClosed = NO;
    window.hasShadow = NO;
    // Never ordered front and never activated (NSApplicationActivationPolicyProhibited).
    WKWebView *webView = [[WKWebView alloc] initWithFrame:frame configuration:config];
    if (webView == nil) {
        ada_remove_path_logging(ruleDir, 3, @"temporary rule directory");
        *errorOut = @"WebKit could not create a WKWebView";
        return nil;
    }
    if (@available(macOS 11.0, *)) {
        webView.pageZoom = 1.0;
    }
    webView.allowsBackForwardNavigationGestures = NO;

    AdaRenderSession *session = [[AdaRenderSession alloc] init];
    session.webView = webView;
    session.window = window;
    session.ruleDir = ruleDir;
    session.documentURL = [NSURL fileURLWithPath:htmlPath];
    session.pdfMode = pdfMode;
    webView.navigationDelegate = session;
    webView.UIDelegate = session;
    if (window.contentView == nil) {
        window.contentView = [[NSView alloc] initWithFrame:frame];
    }
    [window.contentView addSubview:webView];
    [window orderOut:nil];
    return session;
}

static void ada_cleanup_session(AdaRenderSession *session)
{
    if (session == nil) {
        return;
    }
    WKWebView *webView = session.webView;
    if (webView != nil) {
        webView.navigationDelegate = nil;
        webView.UIDelegate = nil;
        [webView stopLoading];
        [webView removeFromSuperview];
    }
    NSWindow *window = session.window;
    if (window != nil) {
        [window orderOut:nil];
        [window close];
    }
    session.webView = nil;
    session.window = nil;
    if (session.ruleDir.length > 0) {
        NSString *ruleDir = session.ruleDir;
        session.ruleDir = nil;
        ada_remove_path_logging(ruleDir, 5, @"temporary rule directory");
    }
}

static void ada_pump_run_loop(NSTimeInterval interval)
{
    [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode
                             beforeDate:[NSDate dateWithTimeIntervalSinceNow:interval]];
}

static BOOL ada_remove_path_logging(NSString *path, int attempts, NSString *what)
{
    if (path.length == 0) {
        return YES;
    }
    NSFileManager *fm = [NSFileManager defaultManager];
    NSError *lastError = nil;
    for (int attempt = 0; attempt < attempts; attempt++) {
        if ([fm removeItemAtPath:path error:&lastError]) {
            return YES;
        }
        if (lastError != nil
            && [lastError.domain isEqualToString:NSCocoaErrorDomain]
            && lastError.code == NSFileNoSuchFileError) {
            return YES;
        }
        if (attempt + 1 < attempts) {
            ada_pump_run_loop(0.05);
        }
    }
    NSString *reason = lastError.localizedDescription ?: @"unknown error";
    fprintf(stderr, "ada-render: warning: cannot remove %s %s: %s\n",
        [what UTF8String], [path UTF8String], [reason UTF8String]);
    return NO;
}

static void ada_cancel_print_operation(NSPrintOperation *operation)
{
    if ([operation respondsToSelector:@selector(cancel)]) {
        [operation cancel];
    }
    operation.printInfo.jobDisposition = NSPrintCancelJob;
    NSPrintOperation *current = [NSPrintOperation currentOperation];
    if (current != nil && current != operation) {
        if ([current respondsToSelector:@selector(cancel)]) {
            [current cancel];
        }
        current.printInfo.jobDisposition = NSPrintCancelJob;
    }
}

static NSString *ada_pdf_temp_path(NSString *outputPath, NSString **errorOut)
{
    NSString *parent = [outputPath stringByDeletingLastPathComponent];
    if (parent.length == 0) {
        parent = @".";
    }
    NSString *tempName = [NSString stringWithFormat:@".ada-render-%@.pdf.tmp",
        [[NSUUID UUID] UUIDString]];
    NSString *tempPath = [parent stringByAppendingPathComponent:tempName];
    struct stat info;
    if (lstat([tempPath fileSystemRepresentation], &info) == 0) {
        *errorOut = [NSString stringWithFormat:@"temporary PDF path %@ already exists", tempPath];
        return nil;
    }
    if (errno != ENOENT) {
        *errorOut = [NSString stringWithFormat:@"cannot inspect temporary PDF path %@: %s",
            tempPath, strerror(errno)];
        return nil;
    }
    return tempPath;
}

static NSBitmapImageRep *ada_bitmap_from_snapshot(NSImage *image, uint32_t width, uint32_t height)
{
    CGImageRef cg = [image CGImageForProposedRect:NULL context:nil hints:nil];
    if (cg == NULL) {
        return nil;
    }
    NSBitmapImageRep *source = [[NSBitmapImageRep alloc] initWithCGImage:cg];
    if (source == nil) {
        return nil;
    }
    if (source.pixelsWide == (NSInteger)width && source.pixelsHigh == (NSInteger)height) {
        return source;
    }
    NSBitmapImageRep *target =
        [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL
                                               pixelsWide:(NSInteger)width
                                               pixelsHigh:(NSInteger)height
                                            bitsPerSample:8
                                          samplesPerPixel:4
                                                 hasAlpha:YES
                                                 isPlanar:NO
                                           colorSpaceName:NSCalibratedRGBColorSpace
                                              bytesPerRow:0
                                             bitsPerPixel:0];
    if (target == nil) {
        return source;
    }
    NSGraphicsContext *context = [NSGraphicsContext graphicsContextWithBitmapImageRep:target];
    if (context == nil) {
        return source;
    }
    [NSGraphicsContext saveGraphicsState];
    [NSGraphicsContext setCurrentContext:context];
    [image drawInRect:NSMakeRect(0, 0, (CGFloat)width, (CGFloat)height)
             fromRect:NSMakeRect(0, 0, image.size.width, image.size.height)
            operation:NSCompositingOperationCopy
             fraction:1.0];
    [NSGraphicsContext restoreGraphicsState];
    return target;
}

static BOOL ada_write_frame_exclusive(NSData *png, NSString *path, NSString **errorOut)
{
    const char *cpath = path.fileSystemRepresentation;
    int fd = open(cpath, O_WRONLY | O_CREAT | O_EXCL, 0644);
    if (fd < 0) {
        int code = errno;
        *errorOut = [NSString stringWithFormat:@"cannot create %@: %s", path, strerror(code)];
        return NO;
    }
    const uint8_t *bytes = (const uint8_t *)png.bytes;
    NSUInteger offset = 0;
    NSUInteger remaining = png.length;
    while (remaining > 0) {
        ssize_t written = write(fd, bytes + offset, remaining);
        if (written < 0) {
            if (errno == EINTR) {
                continue;
            }
            int code = errno;
            close(fd);
            unlink(cpath);
            *errorOut = [NSString stringWithFormat:@"cannot write %@: %s", path, strerror(code)];
            return NO;
        }
        offset += (NSUInteger)written;
        remaining -= (NSUInteger)written;
    }
    if (close(fd) != 0) {
        int code = errno;
        unlink(cpath);
        *errorOut = [NSString stringWithFormat:@"cannot write %@: %s", path, strerror(code)];
        return NO;
    }
    return YES;
}

static BOOL ada_save_snapshot(NSImage *image, uint32_t width, uint32_t height, NSString *outdir,
    uint32_t fileIndex, NSString **errorOut)
{
    if (image == nil) {
        *errorOut = @"WebKit did not return a snapshot";
        return NO;
    }
    NSBitmapImageRep *rep = ada_bitmap_from_snapshot(image, width, height);
    if (rep == nil) {
        *errorOut = @"WebKit snapshot could not be converted to PNG";
        return NO;
    }
    NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    if (png == nil || png.length == 0) {
        *errorOut = @"WebKit snapshot PNG is empty";
        return NO;
    }
    NSString *path = [outdir stringByAppendingPathComponent:
        [NSString stringWithFormat:@"frame-%04u.png", fileIndex]];
    NSString *writeMessage = nil;
    if (!ada_write_frame_exclusive(png, path, &writeMessage)) {
        *errorOut = writeMessage;
        return NO;
    }
    return YES;
}

static BOOL ada_wait_until(BOOL (^condition)(void), NSTimeInterval deadline,
    AdaRenderSession *session)
{
    while (!session.failed && !condition()) {
        if ([NSDate timeIntervalSinceReferenceDate] >= deadline) {
            return NO;
        }
        ada_pump_run_loop(0.01);
    }
    return !session.failed;
}

int ada_render_webkit(const char *html, const char *outdir, uint32_t fps, uint32_t frames,
    int width, int height, uint32_t start)
{
    @autoreleasepool {
        if (html == NULL || outdir == NULL || width <= 0 || height <= 0 || frames == 0) {
            fprintf(stderr, "ada-render: invalid arguments for the macOS renderer\n");
            return 1;
        }
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];

        NSString *htmlPath = [NSString stringWithUTF8String:html];
        NSString *outdirPath = [NSString stringWithUTF8String:outdir];
        if (htmlPath == nil || outdirPath == nil) {
            fprintf(stderr, "ada-render: paths must be valid UTF-8\n");
            return 1;
        }

        NSString *setupError = nil;
        AdaRenderSession *session = ada_setup_session(htmlPath, (uint32_t)width, (uint32_t)height,
            NO, fps, &setupError);
        if (session == nil) {
            NSString *setupMessage = setupError ?: @"cannot create WKWebView";
            fprintf(stderr, "ada-render: %s\n", [setupMessage UTF8String]);
            return 1;
        }

        NSURL *htmlURL = [NSURL fileURLWithPath:htmlPath];
        NSURL *readAccessURL = [htmlURL URLByDeletingLastPathComponent];
        WKWebView *webView = session.webView;

        NSTimeInterval loadDeadline = [NSDate timeIntervalSinceReferenceDate] + ADA_TIMEOUT_SECONDS;
        [webView loadFileURL:htmlURL allowingReadAccessToURL:readAccessURL];

        __block BOOL pollInFlight = NO;
        __block NSTimeInterval nextReadyPoll = 0.0;
        BOOL readyOk = ada_wait_until(^BOOL {
            if (!session.loaded || session.ready) {
                return session.ready;
            }
            NSTimeInterval now = [NSDate timeIntervalSinceReferenceDate];
            if (!pollInFlight && now >= nextReadyPoll) {
                pollInFlight = YES;
                nextReadyPoll = now + 0.025;
                [webView evaluateJavaScript:@"window.__ready === true"
                          completionHandler:^(id result, NSError *error) {
                              pollInFlight = NO;
                              if (session.failed) {
                                  return;
                              }
                              if (error != nil) {
                                  [session failWithMessage:
                                      [NSString stringWithFormat:@"could not read window.__ready: %@",
                                          error.localizedDescription ?: @"unknown error"]];
                                  return;
                              }
                              if ([result isKindOfClass:[NSNumber class]] && [result boolValue]) {
                                  session.ready = YES;
                              }
                          }];
            }
            return NO;
        }, loadDeadline, session);
        if (!readyOk && !session.failed) {
            [session failWithMessage:@"timed out waiting for the HTML to load and window.__ready (15 s)"];
        }

        if (!session.failed) {
            for (uint32_t completed = 0; completed < frames; completed++) {
                if (session.failed) {
                    break;
                }
                uint32_t index = start + completed;
                NSTimeInterval frameDeadline =
                    [NSDate timeIntervalSinceReferenceDate] + ADA_TIMEOUT_SECONDS;
                __block BOOL scriptDone = NO;
                __block NSString *scriptError = nil;
                if (@available(macOS 11.0, *)) {
                    // rAF is suspended in hidden/offscreen WKWebViews on recent macOS, so
                    // race two frames against a bounded timer and force a synchronous layout
                    // flush before the snapshot. The page is still painted through WebKit's
                    // snapshot path when rAF never fires.
                    NSString *body =
                        @"await window.__setFrame(index);"
                         "if (document.documentElement) {"
                         "void document.documentElement.offsetHeight;"
                         "}"
                         "await new Promise(function (resolve) {"
                         "var settled = false;"
                         "function finish() {"
                         "if (!settled) { settled = true; resolve(); }"
                         "}"
                         "requestAnimationFrame(function () {"
                         "requestAnimationFrame(finish);"
                         "});"
                         "setTimeout(finish, 50);"
                         "});"
                         "return true;";
                    [webView callAsyncJavaScript:body
                        arguments:@{@"index" : @(index)}
                          inFrame:nil
                   inContentWorld:[WKContentWorld pageWorld]
                completionHandler:^(id result, NSError *error) {
                    (void)result;
                    scriptDone = YES;
                    if (error != nil) {
                        scriptError = [NSString stringWithFormat:@"window.__setFrame failed: %@",
                                                  error.localizedDescription ?: @"unknown error"];
                    }
                }];
                } else {
                    scriptDone = YES;
                    scriptError = @"ada-render requires macOS 11 or newer for WKWebView frames";
                }
                BOOL scriptOk = ada_wait_until(^BOOL { return scriptDone; }, frameDeadline, session);
                if (session.failed) {
                    break;
                }
                if (!scriptOk) {
                    [session failWithMessage:@"timed out rendering a frame (15 s)"];
                    break;
                }
                if (scriptError != nil) {
                    [session failWithMessage:scriptError];
                    break;
                }

                __block BOOL snapshotDone = NO;
                __block NSImage *snapshot = nil;
                __block NSString *snapshotError = nil;
                [webView takeSnapshotWithConfiguration:nil
                                      completionHandler:^(NSImage *image, NSError *error) {
                                          snapshot = image;
                                          snapshotDone = YES;
                                          if (error != nil) {
                                              snapshotError = [NSString
                                                  stringWithFormat:@"WebKit snapshot failed: %@",
                                                  error.localizedDescription ?: @"unknown error"];
                                          }
                                      }];
                BOOL snapshotOk =
                    ada_wait_until(^BOOL { return snapshotDone; }, frameDeadline, session);
                if (session.failed) {
                    break;
                }
                if (!snapshotOk) {
                    [session failWithMessage:@"timed out rendering a frame (15 s)"];
                    break;
                }
                if (snapshotError != nil) {
                    [session failWithMessage:snapshotError];
                    break;
                }
                NSString *saveError = nil;
                if (!ada_save_snapshot(snapshot, (uint32_t)width, (uint32_t)height, outdirPath,
                        completed + 1, &saveError)) {
                    [session failWithMessage:saveError ?: @"cannot save frame"];
                    break;
                }
                printf("frame %u/%u\n", completed + 1, frames);
                fflush(stdout);
            }
        }

        BOOL failed = session.failed;
        NSString *message = session.errorMessage;
        ada_cleanup_session(session);
        if (failed) {
            NSString *failureMessage = message ?: @"WKWebView rendering failed";
            fprintf(stderr, "ada-render: %s\n", [failureMessage UTF8String]);
            return 1;
        }
        return 0;
    }
}

int ada_render_pdf(const char *html, const char *output_pdf)
{
    @autoreleasepool {
        if (html == NULL || output_pdf == NULL) {
            fprintf(stderr, "ada-render: invalid arguments for the macOS PDF renderer\n");
            return 1;
        }
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];

        NSString *htmlPath = [NSString stringWithUTF8String:html];
        NSString *outputPath = [NSString stringWithUTF8String:output_pdf];
        if (htmlPath == nil || outputPath == nil) {
            fprintf(stderr, "ada-render: paths must be valid UTF-8\n");
            return 1;
        }

        NSString *setupError = nil;
        AdaRenderSession *session = ada_setup_session(htmlPath, 900, 1200, YES, 0, &setupError);
        if (session == nil) {
            NSString *setupMessage = setupError ?: @"cannot create WKWebView";
            fprintf(stderr, "ada-render: %s\n", [setupMessage UTF8String]);
            return 1;
        }

        NSURL *htmlURL = [NSURL fileURLWithPath:htmlPath];
        NSURL *readAccessURL = [htmlURL URLByDeletingLastPathComponent];
        WKWebView *webView = session.webView;

        NSTimeInterval loadDeadline = [NSDate timeIntervalSinceReferenceDate] + ADA_TIMEOUT_SECONDS;
        [webView loadFileURL:htmlURL allowingReadAccessToURL:readAccessURL];
        BOOL loadedOk = ada_wait_until(^BOOL { return session.loaded; }, loadDeadline, session);
        if (!loadedOk && !session.failed) {
            [session failWithMessage:@"timed out waiting for HTML to load for PDF export (15 s)"];
        }

        NSString *tempPath = nil;
        if (!session.failed) {
            NSString *tempError = nil;
            tempPath = ada_pdf_temp_path(outputPath, &tempError);
            if (tempPath == nil) {
                [session failWithMessage:tempError ?: @"cannot create a temporary PDF path"];
            }
        }

        if (!session.failed) {
            NSPrintInfo *info = [[NSPrintInfo alloc] init];
            info.paperSize = NSMakeSize(595.28, 841.89);
            info.orientation = NSPaperOrientationPortrait;
            info.topMargin = 0.35 * 72.0;
            info.bottomMargin = 0.35 * 72.0;
            info.leftMargin = 0.35 * 72.0;
            info.rightMargin = 0.35 * 72.0;
            info.horizontalPagination = NSPrintingPaginationModeAutomatic;
            info.verticalPagination = NSPrintingPaginationModeAutomatic;
            info.jobDisposition = NSPrintSaveJob;
            [info.dictionary setObject:[NSURL fileURLWithPath:tempPath]
                                forKey:NSPrintJobSavingURL];
            [info.dictionary setObject:@NO forKey:NSPrintHeaderAndFooter];

            NSPrintOperation *operation = nil;
            if (@available(macOS 11.0, *)) {
                operation = [webView printOperationWithPrintInfo:info];
            }
            if (operation == nil) {
                [session failWithMessage:@"WebKit could not create the PDF print operation"];
            } else {
                operation.showsPrintPanel = NO;
                operation.showsProgressPanel = NO;
                [operation runOperationModalForWindow:session.window
                                             delegate:session
                                      didRunSelector:@selector(printOperationDidRun:success:contextInfo:)
                                          contextInfo:NULL];
                NSTimeInterval printDeadline =
                    [NSDate timeIntervalSinceReferenceDate] + ADA_TIMEOUT_SECONDS;
                while (!session.printDone && !session.failed) {
                    if ([NSDate timeIntervalSinceReferenceDate] >= printDeadline) {
                        break;
                    }
                    ada_pump_run_loop(0.01);
                }
                if (!session.printDone) {
                    ada_cancel_print_operation(operation);
                    NSTimeInterval cancelDeadline =
                        [NSDate timeIntervalSinceReferenceDate] + 1.0;
                    while (!session.printDone
                           && [NSDate timeIntervalSinceReferenceDate] < cancelDeadline) {
                        ada_pump_run_loop(0.01);
                    }
                    if (!session.failed) {
                        [session failWithMessage:@"timed out printing HTML to PDF (15 s)"];
                    }
                }
                if (!session.failed && session.printDone && !session.printSuccess) {
                    [session failWithMessage:@"WebKit failed to print HTML to PDF"];
                }
                if (!session.failed && session.printDone && session.printSuccess) {
                    NSError *attributeError = nil;
                    NSDictionary *attributes = [[NSFileManager defaultManager]
                        attributesOfItemAtPath:tempPath
                                         error:&attributeError];
                    NSNumber *fileSize = attributes[NSFileSize];
                    if (attributes == nil) {
                        [session failWithMessage:
                            [NSString stringWithFormat:@"PDF output %@ was not created: %@",
                                outputPath,
                                attributeError.localizedDescription ?: @"missing file"]];
                    } else if (fileSize == nil || [fileSize unsignedLongLongValue] == 0) {
                        [session failWithMessage:
                            [NSString stringWithFormat:@"PDF output %@ is empty", outputPath]];
                    } else if (session.failed) {
                        // A failure raised while printing or checking must not replace the target.
                    } else if (rename([tempPath fileSystemRepresentation],
                                   [outputPath fileSystemRepresentation]) != 0) {
                        int renameError = errno;
                        [session failWithMessage:
                            [NSString stringWithFormat:@"cannot write %@: %s",
                                outputPath, strerror(renameError)]];
                    } else {
                        tempPath = nil;
                    }
                }
            }
        }
        if (session.failed && tempPath != nil) {
            ada_remove_path_logging(tempPath, 5, @"temporary PDF output");
            tempPath = nil;
        }

        BOOL failed = session.failed;
        NSString *message = session.errorMessage;
        ada_cleanup_session(session);
        if (failed) {
            NSString *failureMessage = message ?: @"WKWebView PDF export failed";
            fprintf(stderr, "ada-render: %s\n", [failureMessage UTF8String]);
            return 1;
        }
        return 0;
    }
}
