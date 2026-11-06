#import "menu.h"

static NSString *configPath = @"";
static NSString *statusMessage = @"Loading configuration…";
static NSString *diagnosticPath = @"";
static NSString *actionError;
static BOOL statusFailed;

@interface MenuController : NSObject <NSMenuDelegate>
@property(nonatomic, strong) NSMenu *menu;
@property(nonatomic, strong) NSStatusItem *statusItem;
@property(nonatomic, strong) NSImage *normalImage;
@property(nonatomic) BOOL configuredVisible;
- (void)refresh;
@end
static MenuController *controller;

@implementation MenuController
- (instancetype)init {
    self = [super init];
    if (self) {
        self.menu = [[NSMenu alloc] initWithTitle:@"Finicky"];
        self.menu.autoenablesItems = NO;
        self.menu.delegate = self;
        [self refresh];
    }
    return self;
}
- (NSMenuItem *)information:(NSString *)text inMenu:(NSMenu *)menu {
    NSString *title = text.length > 110 ? [[text substringToIndex:107] stringByAppendingString:@"…"] : text;
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:NULL keyEquivalent:@""];
    item.enabled = NO;
    item.toolTip = text;
    [menu addItem:item];
    return item;
}
- (void)action:(NSString *)title selector:(SEL)selector inMenu:(NSMenu *)menu enabled:(BOOL)enabled {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:selector keyEquivalent:@""];
    item.target = self;
    item.enabled = enabled;
    [menu addItem:item];
}
- (NSString *)details {
    NSString *message = actionError.length ? [NSString stringWithFormat:@"Finicky needs attention\n%@\n\n%@",actionError,statusMessage] : statusMessage;
    return [NSString stringWithFormat:@"%@\n\nConfiguration\n%@",message,configPath];
}
- (void)refresh {
    [self.menu removeAllItems];
    BOOL failed = statusFailed || actionError.length > 0;
    NSArray<NSString *> *lines = [[self details] componentsSeparatedByString:@"\n"];
    [self information:lines.firstObject inMenu:self.menu];
    if (lines.count > 1 && [lines[1] length]) [self information:lines[1] inMenu:self.menu];

    NSMenuItem *details = [[NSMenuItem alloc] initWithTitle:@"Details" action:NULL keyEquivalent:@""];
    details.submenu = [[NSMenu alloc] initWithTitle:@"Details"];
    details.submenu.autoenablesItems = NO;
    NSUInteger displayed = 0;
    for (NSString *line in lines) {
        if (!line.length) continue;
        if (++displayed > 40) {
            [self information:@"More details available with Copy Details" inMenu:details.submenu];
            break;
        }
        [self information:line inMenu:details.submenu];
    }
    [self.menu addItem:details];
    [self.menu addItem:NSMenuItem.separatorItem];
    [self action:@"Open Config" selector:@selector(openConfig:) inMenu:self.menu enabled:configPath.length > 0];
    [self action:@"Reload Config" selector:@selector(reload:) inMenu:self.menu enabled:YES];
    [self action:@"View Logs" selector:@selector(viewLogs:) inMenu:self.menu enabled:diagnosticPath.length > 0];
    [self action:@"Copy Details" selector:@selector(copyDetails:) inMenu:self.menu enabled:YES];
    [self.menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *quit = [[NSMenuItem alloc] initWithTitle:@"Quit" action:@selector(terminate:) keyEquivalent:@"q"];
    quit.target = NSApp;
    [self.menu addItem:quit];

    self.statusItem.visible = self.configuredVisible || failed;
    self.statusItem.button.image = failed ? [NSImage imageWithSystemSymbolName:@"exclamationmark.circle" accessibilityDescription:@"Finicky needs attention"] : self.normalImage;
    self.statusItem.button.image.template = YES;
    self.statusItem.button.toolTip = [NSString stringWithFormat:@"Finicky: %@",lines.firstObject];
}
- (void)menuWillOpen:(NSMenu *)menu { MenuOpened(); }
- (void)showError:(NSError *)error {
    actionError = [error.localizedDescription copy];
    [self refresh];
}
- (void)openConfig:(id)sender {
    if (!configPath.length) return;
    if (![NSFileManager.defaultManager fileExistsAtPath:configPath]) {
        NSError *error = nil;
        [NSFileManager.defaultManager createDirectoryAtPath:configPath.stringByDeletingLastPathComponent withIntermediateDirectories:YES attributes:nil error:&error];
        NSString *starter = @"default_browser = \"chrome\"\n\n[browsers.chrome]\napp = \"Google Chrome\"\n";
        if (!error) [starter writeToFile:configPath atomically:YES encoding:NSUTF8StringEncoding error:&error];
        if (error) { [self showError:error]; return; }
    }
    [self openFile:configPath application:@"com.apple.TextEdit"];
}
- (void)openFile:(NSString *)path application:(NSString *)bundleID {
    NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
    NSURL *app = [workspace URLForApplicationWithBundleIdentifier:bundleID];
    if (!app) {
        [self showError:[NSError errorWithDomain:NSCocoaErrorDomain code:NSFileNoSuchFileError
            userInfo:@{NSLocalizedDescriptionKey:[NSString stringWithFormat:@"Could not find %@",bundleID]}]];
        return;
    }
    [workspace openURLs:@[[NSURL fileURLWithPath:path]] withApplicationAtURL:app
        configuration:NSWorkspaceOpenConfiguration.configuration completionHandler:^(NSRunningApplication *running, NSError *error) {
        if (error) dispatch_async(dispatch_get_main_queue(), ^{ [self showError:error]; });
    }];
}
- (void)reload:(id)sender { ReloadConfig(); }
- (void)viewLogs:(id)sender {
    if (diagnosticPath.length) [self openFile:diagnosticPath application:@"com.apple.Console"];
}
- (void)copyDetails:(id)sender {
    [NSPasteboard.generalPasteboard clearContents];
    [NSPasteboard.generalPasteboard setString:self.details forType:NSPasteboardTypeString];
}
@end

NSMenu *CreateStatusMenu(NSStatusItem *item, bool visible) {
    if (!controller) controller = [[MenuController alloc] init];
    controller.statusItem = item;
    controller.normalImage = item.button.image;
    controller.configuredVisible = visible;
    [controller refresh];
    return controller.menu;
}
void ShowStatusMenu(void) {
    if (controller.statusItem) {
        controller.statusItem.visible = YES;
        [controller.statusItem.button performClick:nil];
    }
}
void SetStatus(const char *path, const char *message, const char *logPath, bool failed) {
    @autoreleasepool {
        NSString *p = [NSString stringWithUTF8String:path];
        NSString *m = [NSString stringWithUTF8String:message];
        NSString *l = [NSString stringWithUTF8String:logPath];
        dispatch_async(dispatch_get_main_queue(), ^{
            configPath = [p copy]; statusMessage = [m copy]; diagnosticPath = [l copy];
            statusFailed = failed; actionError = nil;
            [controller refresh];
        });
    }
}
