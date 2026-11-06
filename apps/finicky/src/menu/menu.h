#ifndef FINICKY_MENU_H
#define FINICKY_MENU_H
#import <Cocoa/Cocoa.h>
NSMenu *CreateStatusMenu(NSStatusItem *item, bool visible);
void ShowStatusMenu(void);
void SetStatus(const char *path, const char *message, const char *logPath, bool failed);
extern void ReloadConfig(void);
extern void MenuOpened(void);
#endif
