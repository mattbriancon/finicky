#import <Cocoa/Cocoa.h>
#include <stdio.h>
#include "../src/menu/menu.m"
static int reloads;
static int openings;
void ReloadConfig(void) { reloads++; }
void MenuOpened(void) { openings++; }

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        BOOL createEarly = argc > 1 && strcmp(argv[1],"early") == 0;
        if (createEarly) CreateStatusMenu(nil,false);
        SetStatus("/test/finicky.toml","Loaded configuration\n4 rules\nwork → Google Chrome\nBuild: test","/test/Finicky.log",false);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!controller) CreateStatusMenu(nil,false);
            NSArray *titles = [controller.menu.itemArray valueForKey:@"title"];
            NSMenu *configMenu = [controller.menu itemWithTitle:@"Config"].submenu;
            if (![titles isEqualToArray:@[@"Config",@"View Logs",@"Quit"]] ||
                ![configMenu itemWithTitle:@"Loaded configuration"] || ![configMenu itemWithTitle:@"4 rules"] ||
                ![controller.details containsString:@"/test/finicky.toml"] ||
                ![controller.details containsString:@"work → Google Chrome"]) {
                fprintf(stderr,"Menu lost status before/after creation\n"); exit(1);
            }
            NSArray *configTitles = [configMenu.itemArray valueForKey:@"title"];
            NSUInteger count = configMenu.numberOfItems;
            if (count < 4 || ![configMenu itemAtIndex:count-4].separatorItem ||
                ![[configTitles subarrayWithRange:NSMakeRange(count-3,3)] isEqualToArray:@[@"Open",@"Reload",@"Copy"]]) {
                fprintf(stderr,"Config actions are not below a separator at the bottom\n"); exit(1);
            }
            for (NSString *title in @[@"Open",@"Reload",@"Copy"]) {
                NSMenuItem *item = [configMenu itemWithTitle:title];
                if (!item || !item.enabled) { fprintf(stderr,"Missing or disabled menu action: %s\n",title.UTF8String); exit(1); }
            }
            if ([configMenu itemWithTitle:@"Loaded configuration"].enabled || NSApp.windows.count != 0) {
                fprintf(stderr,"Status is actionable or a window was created\n"); exit(1);
            }
            [controller reload:nil];
            [controller menuWillOpen:controller.menu];
            if (reloads != 1 || openings != 1) { fprintf(stderr,"Menu callbacks were not delivered\n"); exit(1); }
            SetStatus("/test/finicky.toml","Finicky needs attention\nRule gov: invalid expression\nStill using last valid configuration","/test/Finicky.log",true);
            dispatch_async(dispatch_get_main_queue(), ^{
                if (!statusFailed || ![[controller.menu itemWithTitle:@"Config"].submenu itemWithTitle:@"Finicky needs attention"] ||
                    ![controller.details containsString:@"Still using last valid configuration"]) {
                    fprintf(stderr,"Configuration error was not exposed in the menu\n"); exit(1);
                }
                SetStatus("/test/finicky.toml","Loaded configuration\n5 rules","/test/Finicky.log",false);
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (statusFailed || ![[controller.menu itemWithTitle:@"Config"].submenu itemWithTitle:@"5 rules"] || [controller.details containsString:@"invalid expression"]) {
                        fprintf(stderr,"Recovery did not replace the error state\n"); exit(1);
                    }
                    NSError *error = [NSError errorWithDomain:NSCocoaErrorDomain code:NSFileReadNoPermissionError
                        userInfo:@{NSLocalizedDescriptionKey:@"Cannot open the log file"}];
                    [controller showError:error];
                    if (![[controller.menu itemWithTitle:@"Config"].submenu itemWithTitle:@"Finicky needs attention"] || ![controller.details containsString:@"Cannot open the log file"] || NSApp.windows.count != 0) {
                        fprintf(stderr,"Action error opened a window or disappeared\n"); exit(1);
                    }
                    NSMutableString *longError = [NSMutableString stringWithString:@"Finicky needs attention\n"];
                    for (int i=0;i<100;i++) [longError appendFormat:@"Diagnostic line %d\n",i];
                    SetStatus("/test/finicky.toml",longError.UTF8String,"/test/Finicky.log",true);
                    dispatch_async(dispatch_get_main_queue(), ^{
                        NSMenu *details = [controller.menu itemWithTitle:@"Config"].submenu;
                        if (details.numberOfItems > 45 || ![controller.details containsString:@"Diagnostic line 99"] || NSApp.windows.count != 0) {
                            fprintf(stderr,"Long diagnostics overflowed the menu or were lost\n"); exit(1);
                        }
                        printf("PASS: menu-only status, errors, recovery, actions, and complete diagnostics; no windows\n");
                        exit(0);
                    });
                });
            });
        });
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW,5*NSEC_PER_SEC),dispatch_get_main_queue(),^{fprintf(stderr,"Native menu test timed out\n");exit(1);});
        [NSApp run];
    }
}
