#include "main.h"
#include "util/info.h"
#import <Cocoa/Cocoa.h>
#import <stdlib.h>
#import <unistd.h>

#import "menu/menu.h"

// Extend BrowseAppDelegate to hold a status item and declare menu action
@interface BrowseAppDelegate ()
@property (nonatomic, strong) NSStatusItem *statusItem;
@end

@implementation BrowseAppDelegate

- (instancetype)initWithOpenMenu:(bool)openMenuOnLaunch initShow:(bool)showMenuItem keepRunning:(bool)keepRunning {
    self = [super init];
    if (self) {
        _openMenuOnLaunch = openMenuOnLaunch;
        _showMenuItem = showMenuItem;
        _keepRunning = keepRunning;
        _receivedURL = false;
    }
    return self;
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    [self createStatusItem];
    if (!self.receivedURL) MenuOpened();
    if (self.openMenuOnLaunch) dispatch_async(dispatch_get_main_queue(), ^{ ShowStatusMenu(); });
}

- (BOOL)applicationShouldHandleReopen:(NSApplication *)sender hasVisibleWindows:(BOOL)flag {
    MenuOpened();
    ShowStatusMenu();
    return YES;
}

- (void)createStatusItem {

    // Create menu bar status item
    self.statusItem = [[NSStatusBar systemStatusBar] statusItemWithLength:NSSquareStatusItemLength];
    // Load the template icon directly from the bundle
    NSString *iconPath = [[NSBundle mainBundle] pathForResource:@"menu-bar" ofType:@"icns"];
    NSImage *icon = [[NSImage alloc] initWithContentsOfFile:iconPath];
    if (icon) {
        icon.template = true;
        icon.size = NSMakeSize(18, 18);
        self.statusItem.button.image = icon;
    }

    self.statusItem.button.toolTip = @"Finicky";
    self.statusItem.menu = CreateStatusMenu(self.statusItem, self.showMenuItem);
}

- (void)observeForeground:(NSNotification *)notification {
    NSRunningApplication *app = notification.userInfo[NSWorkspaceApplicationKey];
    ObserveForeground((char *)[(app.bundleIdentifier ?: @"") UTF8String]);
}

- (void)applicationWillFinishLaunching:(NSNotification *)aNotification
{
    [[[NSWorkspace sharedWorkspace] notificationCenter] addObserver:self
        selector:@selector(observeForeground:)
        name:NSWorkspaceDidActivateApplicationNotification object:nil];
    NSRunningApplication *front = [[NSWorkspace sharedWorkspace] frontmostApplication];
    ObserveForeground((char *)[(front.bundleIdentifier ?: @"") UTF8String]);
    NSAppleEventManager *appleEventManager = [NSAppleEventManager sharedAppleEventManager];
    [appleEventManager setEventHandler:self
                    andSelector:@selector(handleGetURLEvent:withReplyEvent:)
                    forEventClass:kInternetEventClass andEventID:kAEGetURL];
}

- (bool)application:(NSApplication *)sender openFile:(NSString *)filename {
    NSLog(@"Opening file: %@", filename);

    // Convert the file path to a file:// URL
    NSURL *fileURL = [NSURL fileURLWithPath:filename];
    NSString *urlString = [fileURL absoluteString];

    // Handle the file URL the same way we handle other URLs
    HandleURL((char*)[urlString UTF8String], NULL, NULL, NULL, false);

    return true;
}

- (void)handleGetURLEvent:(NSAppleEventDescriptor *)event
        withReplyEvent:(NSAppleEventDescriptor *)replyEvent {

    // Get the application that opened the URL, if available
    int32_t pid = [[event attributeDescriptorForKeyword:keySenderPIDAttr] int32Value];
    NSRunningApplication *application = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
    const char *url = [[[event paramDescriptorForKeyword:keyDirectObject] stringValue] UTF8String];
    const char *name = NULL;
    const char *bundleId = NULL;
    const char *path = NULL;

    self.receivedURL = true;

    NSRunningApplication *frontApp = [[NSWorkspace sharedWorkspace] frontmostApplication];

    // Assume Finicky is in front if we are not keeping running, since there's no good way
    // to detect if Finicky was launched in the background
    bool finickyIsInFront =  !self.keepRunning || [frontApp isEqual:[NSRunningApplication currentApplication]];

    if (application) {
        NSString *appName = [application localizedName];
        NSString *appBundleID = [application bundleIdentifier];
        NSString *appPath = [[application bundleURL] path];

        name = [appName UTF8String];
        bundleId = [appBundleID UTF8String];
        path = [appPath UTF8String];
    } else {
        NSLog(@"No running application found with PID: %d", pid);
    }

    // If Finicky isn't frontmost, we take that to mean that the browser should, by default, be opened in the background
    HandleURL((char*)url, (char*)name, (char*)bundleId, (char*)path, !finickyIsInFront);
}

- (bool)application:(NSApplication *)application willContinueUserActivityWithType:(NSString *)userActivityType {
    return [userActivityType isEqualToString:NSUserActivityTypeBrowsingWeb];
}

- (bool)application:(NSApplication *)application continueUserActivity:(NSUserActivity *)userActivity restorationHandler:(void (^)(NSArray<id<NSUserActivityRestoring>> * _Nullable))restorationHandler {
    if (![userActivity.activityType isEqualToString:NSUserActivityTypeBrowsingWeb]) {
        return false;
    }

    NSURL *url = userActivity.webpageURL;
    if (!url) {
        return false;
    }

    HandleURL((char*)[[url absoluteString] UTF8String], NULL, NULL, NULL, false);
    return true;
}

- (void)application:(NSApplication *)application didFailToContinueUserActivityWithType:(NSString *)userActivityType error:(NSError *)error {
    // Handle failure if needed
}

@end

void RunApp(bool openMenuOnLaunch, bool showStatusItem, bool keepRunning) {
    @autoreleasepool {
        // Initialize on the main thread directly, not async
        [NSApplication sharedApplication];

        BrowseAppDelegate *app = [[BrowseAppDelegate alloc] initWithOpenMenu:openMenuOnLaunch initShow:showStatusItem keepRunning:keepRunning];
        [NSApp setDelegate:app];

        [NSApp finishLaunching];
        [NSApp run];
    }
}
