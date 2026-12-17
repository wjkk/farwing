// Farwing macOS native WKWebView host for the modern Control Center UI.
// Embeds a frameless-titlebar WKWebView inside the existing winit NSWindow
// contentView, serving the compiled single-file React/Tailwind bundle over a
// custom `farwing-ui://` scheme (no localhost port, zero white flash, native
// macOS Edit menu shortcuts, smooth drag regions, and instant hide/show handoff
// to the zero-copy Metal remote desktop viewer).

#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/QuartzCore.h>
#import <WebKit/WebKit.h>

#include <cstdint>
#include <cstdlib>
#include <cstring>

typedef void (*FwWebViewMessageFn)(void* ctx, const uint8_t* ptr, size_t len);
typedef void (*FwWebViewReadyFn)(void* ctx);

static NSColor* fw_obsidian_bg() {
    return [NSColor colorWithSRGBRed:(9.0 / 255.0)
                               green:(10.0 / 255.0)
                                blue:(15.0 / 255.0)
                               alpha:1.0];
}

static void fw_ensure_edit_menu() {
    NSMenu* mainMenu = [NSApp mainMenu];
    if (!mainMenu) {
        mainMenu = [[NSMenu alloc] initWithTitle:@""];
        [NSApp setMainMenu:mainMenu];
    }

    // Ensure an App menu item exists at index 0.
    if (mainMenu.numberOfItems == 0) {
        NSMenuItem* appItem = [[NSMenuItem alloc] initWithTitle:@"Farwing" action:nil keyEquivalent:@""];
        NSMenu* appMenu = [[NSMenu alloc] initWithTitle:@"Farwing"];
        [appMenu addItemWithTitle:@"Quit Farwing" action:@selector(terminate:) keyEquivalent:@"q"];
        appItem.submenu = appMenu;
        [mainMenu addItem:appItem];
    }

    // Check if an Edit menu with copy: already exists.
    for (NSMenuItem* top in mainMenu.itemArray) {
        if (!top.submenu) continue;
        for (NSMenuItem* item in top.submenu.itemArray) {
            if (item.action == @selector(copy:)) {
                return;
            }
        }
    }

    NSMenuItem* editItem = [[NSMenuItem alloc] initWithTitle:@"Edit" action:nil keyEquivalent:@""];
    NSMenu* editMenu = [[NSMenu alloc] initWithTitle:@"Edit"];
    [editMenu addItemWithTitle:@"Undo" action:@selector(undo:) keyEquivalent:@"z"];
    NSMenuItem* redo = [[NSMenuItem alloc] initWithTitle:@"Redo" action:@selector(redo:) keyEquivalent:@"Z"];
    redo.keyEquivalentModifierMask = NSEventModifierFlagCommand | NSEventModifierFlagShift;
    [editMenu addItem:redo];
    [editMenu addItem:[NSMenuItem separatorItem]];
    [editMenu addItemWithTitle:@"Cut" action:@selector(cut:) keyEquivalent:@"x"];
    [editMenu addItemWithTitle:@"Copy" action:@selector(copy:) keyEquivalent:@"c"];
    [editMenu addItemWithTitle:@"Paste" action:@selector(paste:) keyEquivalent:@"v"];
    [editMenu addItemWithTitle:@"Select All" action:@selector(selectAll:) keyEquivalent:@"a"];
    editItem.submenu = editMenu;
    [mainMenu addItem:editItem];
}

static void fw_apply_window_chrome(NSWindow* window, BOOL unified) {
    if (!window) return;
    window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    window.backgroundColor = fw_obsidian_bg();
    if (unified) {
        window.styleMask |= NSWindowStyleMaskFullSizeContentView;
        window.titlebarAppearsTransparent = YES;
        window.titleVisibility = NSWindowTitleHidden;
        if (@available(macOS 11.0, *)) {
            window.toolbarStyle = NSWindowToolbarStyleUnified;
            window.titlebarSeparatorStyle = NSTitlebarSeparatorStyleNone;
        }
    } else {
        window.styleMask &= ~NSWindowStyleMaskFullSizeContentView;
        window.titlebarAppearsTransparent = NO;
        window.titleVisibility = NSWindowTitleVisible;
    }
}

@interface FwWebView : WKWebView
@property (nonatomic, strong) NSEvent* lastMouseDownEvent;
@property (nonatomic, assign) BOOL allowDevtools;
@end

@implementation FwWebView
- (BOOL)acceptsFirstMouse:(NSEvent*)event {
    (void)event;
    return YES;
}

- (void)mouseDown:(NSEvent*)event {
    self.lastMouseDownEvent = event;
    [super mouseDown:event];
}

- (void)willOpenMenu:(NSMenu*)menu withEvent:(NSEvent*)event {
    [super willOpenMenu:menu withEvent:event];
    if (self.allowDevtools) return;
    // Keep text editing actions (Cut/Copy/Paste/Look Up), hide WebKit Reload/Navigation items.
    NSMutableArray<NSMenuItem*>* toRemove = [NSMutableArray array];
    for (NSMenuItem* item in menu.itemArray) {
        NSString* ident = item.identifier ?: @"";
        if ([ident containsString:@"Reload"] ||
            [ident containsString:@"GoBack"] ||
            [ident containsString:@"GoForward"] ||
            [ident containsString:@"InspectElement"]) {
            [toRemove addObject:item];
        }
    }
    for (NSMenuItem* item in toRemove) {
        [menu removeItem:item];
    }
}
@end

@interface FwSchemeHandler : NSObject <WKURLSchemeHandler>
@property (nonatomic, strong) NSData* htmlData;
@end

@implementation FwSchemeHandler
- (void)webView:(WKWebView*)webView startURLSchemeTask:(id<WKURLSchemeTask>)urlSchemeTask {
    (void)webView;
    NSURL* url = urlSchemeTask.request.URL ?: [NSURL URLWithString:@"farwing-ui://app/index.html"];
    NSData* body = self.htmlData ?: [NSData data];
    NSDictionary* headers = @{
        @"Content-Type": @"text/html; charset=utf-8",
        @"Content-Length": [NSString stringWithFormat:@"%lu", (unsigned long)body.length],
        @"Cache-Control": @"no-store",
    };
    NSHTTPURLResponse* resp = [[NSHTTPURLResponse alloc] initWithURL:url
                                                          statusCode:200
                                                         HTTPVersion:@"HTTP/1.1"
                                                        headerFields:headers];
    [urlSchemeTask didReceiveResponse:resp];
    [urlSchemeTask didReceiveData:body];
    [urlSchemeTask didFinish];
}

- (void)webView:(WKWebView*)webView stopURLSchemeTask:(id<WKURLSchemeTask>)urlSchemeTask {
    (void)webView;
    (void)urlSchemeTask;
}
@end

@interface FwBridgeHandler : NSObject <WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate>
@property (nonatomic, weak) FwWebView* webView;
@property (nonatomic, assign) void* ctx;
@property (nonatomic, assign) FwWebViewMessageFn onMessage;
@property (nonatomic, assign) FwWebViewReadyFn onReady;
@end

@implementation FwBridgeHandler
- (void)userContentController:(WKUserContentController*)userContentController
      didReceiveScriptMessage:(WKScriptMessage*)message {
    (void)userContentController;
    NSString* body = nil;
    if ([message.body isKindOfClass:[NSString class]]) {
        body = (NSString*)message.body;
    } else if ([NSJSONSerialization isValidJSONObject:message.body]) {
        NSData* data = [NSJSONSerialization dataWithJSONObject:message.body options:0 error:nil];
        if (data) {
            body = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
        }
    }
    if (!body) return;

    // Fast-path native window chrome actions directly on the AppKit main thread.
    if ([body isEqualToString:@"__drag"]) {
        FwWebView* wv = self.webView;
        NSWindow* win = wv.window;
        NSEvent* ev = wv.lastMouseDownEvent ?: [NSApp currentEvent];
        if (win && ev) {
            [win performWindowDragWithEvent:ev];
        }
        return;
    }
    if ([body isEqualToString:@"__zoom"]) {
        NSWindow* win = self.webView.window;
        if (win) {
            [win performZoom:nil];
        }
        return;
    }

    if (self.onMessage) {
        NSData* utf8 = [body dataUsingEncoding:NSUTF8StringEncoding];
        if (utf8 && utf8.length > 0) {
            self.onMessage(self.ctx, static_cast<const uint8_t*>(utf8.bytes), utf8.length);
        }
    }
}

- (void)webView:(WKWebView*)webView didFinishNavigation:(WKNavigation*)navigation {
    (void)webView;
    (void)navigation;
    if (self.onReady) {
        self.onReady(self.ctx);
    }
}

- (void)webView:(WKWebView*)webView
    decidePolicyForNavigationAction:(WKNavigationAction*)navigationAction
                    decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    (void)webView;
    NSURL* url = navigationAction.request.URL;
    NSString* scheme = url.scheme.lowercaseString;
    if ([scheme isEqualToString:@"farwing-ui"] || [scheme isEqualToString:@"about"]) {
        decisionHandler(WKNavigationActionPolicyAllow);
        return;
    }
    if ([scheme isEqualToString:@"http"] || [scheme isEqualToString:@"https"]) {
        [[NSWorkspace sharedWorkspace] openURL:url];
    }
    decisionHandler(WKNavigationActionPolicyCancel);
}

- (WKWebView*)webView:(WKWebView*)webView
    createWebViewWithConfiguration:(WKWebViewConfiguration*)configuration
               forNavigationAction:(WKNavigationAction*)navigationAction
                    windowFeatures:(WKWindowFeatures*)windowFeatures {
    (void)webView;
    (void)configuration;
    (void)windowFeatures;
    NSURL* url = navigationAction.request.URL;
    if (url && ([url.scheme.lowercaseString isEqualToString:@"http"] ||
                [url.scheme.lowercaseString isEqualToString:@"https"])) {
        [[NSWorkspace sharedWorkspace] openURL:url];
    }
    return nil;
}
@end

struct FwMacWebViewHost {
    __weak NSView* parentView = nil;
    FwWebView* webView = nil;
    FwBridgeHandler* handler = nil;
    FwSchemeHandler* scheme = nil;
};

extern "C" {

void* fw_macos_webview_create(
    void* ns_view_ptr,
    const uint8_t* html_ptr,
    size_t html_len,
    void* ctx,
    FwWebViewMessageFn on_message,
    FwWebViewReadyFn on_ready
) {
    if (!ns_view_ptr || !html_ptr || html_len == 0) {
        return nullptr;
    }
    @autoreleasepool {
        NSView* parentView = (__bridge NSView*)ns_view_ptr;
        NSWindow* window = parentView.window;
        fw_ensure_edit_menu();
        fw_apply_window_chrome(window, YES);

        WKWebViewConfiguration* config = [[WKWebViewConfiguration alloc] init];
        config.suppressesIncrementalRendering = YES;
        const char* devEnv = getenv("FARWING_WEBVIEW_DEVTOOLS");
        BOOL devtools = (devEnv && strcmp(devEnv, "1") == 0);
        if (devtools) {
            @try {
                [config.preferences setValue:@YES forKey:@"developerExtrasEnabled"];
            } @catch (NSException* e) {
                (void)e;
            }
        }

        FwSchemeHandler* scheme = [[FwSchemeHandler alloc] init];
        scheme.htmlData = [NSData dataWithBytes:html_ptr length:html_len];
        [config setURLSchemeHandler:scheme forURLScheme:@"farwing-ui"];

        FwBridgeHandler* handler = [[FwBridgeHandler alloc] init];
        handler.ctx = ctx;
        handler.onMessage = on_message;
        handler.onReady = on_ready;
        [config.userContentController addScriptMessageHandler:handler name:@"farwing"];

        FwWebView* webView = [[FwWebView alloc] initWithFrame:parentView.bounds configuration:config];
        webView.allowDevtools = devtools;
        webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        webView.navigationDelegate = handler;
        webView.UIDelegate = handler;
        handler.webView = webView;

        // Prevent white flash before CSS paints.
        @try {
            [webView setValue:@NO forKey:@"drawsBackground"];
        } @catch (NSException* e) {
            (void)e;
        }
        webView.wantsLayer = YES;
        webView.layer.backgroundColor = fw_obsidian_bg().CGColor;

        [parentView addSubview:webView positioned:NSWindowAbove relativeTo:nil];
        if (window) {
            [window makeFirstResponder:webView];
        }

        NSURL* startUrl = [NSURL URLWithString:@"farwing-ui://app/index.html"];
        [webView loadRequest:[NSURLRequest requestWithURL:startUrl]];

        auto* host = new FwMacWebViewHost();
        host->parentView = parentView;
        host->webView = webView;
        host->handler = handler;
        host->scheme = scheme;
        return host;
    }
}

void fw_macos_webview_eval_js(void* handle, const uint8_t* js_ptr, size_t js_len) {
    if (!handle || !js_ptr || js_len == 0) return;
    @autoreleasepool {
        auto* host = static_cast<FwMacWebViewHost*>(handle);
        if (!host->webView) return;
        NSString* script = [[NSString alloc] initWithBytes:js_ptr
                                                    length:js_len
                                                  encoding:NSUTF8StringEncoding];
        if (!script) return;
        [host->webView evaluateJavaScript:script completionHandler:nil];
    }
}

void fw_macos_webview_set_visible(void* handle, bool visible) {
    if (!handle) return;
    @autoreleasepool {
        auto* host = static_cast<FwMacWebViewHost*>(handle);
        if (!host->webView) return;
        NSView* parentView = host->parentView;
        NSWindow* window = parentView ? parentView.window : host->webView.window;
        if (visible) {
            fw_apply_window_chrome(window, YES);
            host->webView.frame = parentView ? parentView.bounds : host->webView.frame;
            host->webView.hidden = NO;
            if (window) {
                [window makeFirstResponder:host->webView];
            }
        } else {
            host->webView.hidden = YES;
            // Keep the unified frameless dark titlebar in Viewer mode so traffic lights
            // integrate directly into the single obsidian viewer toolbar (no double header).
            fw_apply_window_chrome(window, YES);
            if (window && parentView) {
                [window makeFirstResponder:parentView];
            }
        }
    }
}

void fw_macos_apply_unified_chrome(void* ns_view_ptr) {
    if (!ns_view_ptr) return;
    @autoreleasepool {
        NSView* view = (__bridge NSView*)ns_view_ptr;
        fw_apply_window_chrome(view.window, YES);
    }
}

void fw_macos_webview_destroy(void* handle) {
    if (!handle) return;
    @autoreleasepool {
        auto* host = static_cast<FwMacWebViewHost*>(handle);
        if (host->webView) {
            [host->webView.configuration.userContentController
                removeScriptMessageHandlerForName:@"farwing"];
            host->webView.navigationDelegate = nil;
            host->webView.UIDelegate = nil;
            [host->webView removeFromSuperview];
        }
        if (host->handler) {
            host->handler.onMessage = nullptr;
            host->handler.onReady = nullptr;
            host->handler.ctx = nullptr;
        }
        delete host;
    }
}

} // extern "C"
