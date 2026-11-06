// browse.h
#ifndef MAIN_H
#define MAIN_H

#ifdef __OBJC__
#import <Cocoa/Cocoa.h>
#endif

#include <syslog.h>
#include <stdbool.h>

extern void ObserveForeground(char *bundleID);
extern void HandleURL(char *url, char *name, char *bundleId, char *path, bool openInBackground);
extern void MenuOpened(void);
extern void ReloadConfig();

#ifdef __OBJC__
@interface BrowseAppDelegate: NSObject<NSApplicationDelegate>
    @property (nonatomic) bool openMenuOnLaunch;
    @property (nonatomic) bool receivedURL;
    @property (nonatomic) bool keepRunning;
    @property (nonatomic) bool showMenuItem;
    - (instancetype)initWithOpenMenu:(bool)openMenuOnLaunch initShow:(bool)showMenuItem keepRunning:(bool)keepRunning;
    - (void)handleGetURLEvent:(NSAppleEventDescriptor *) event withReplyEvent:(NSAppleEventDescriptor *)replyEvent;
    - (bool)application:(NSApplication *)sender openFile:(NSString *)filename;
@end
#endif

void RunApp(bool openMenuOnLaunch, bool showStatusItem, bool keepRunning);

#endif /* MAIN_H */
