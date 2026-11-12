#import "info.h"
#import <Cocoa/Cocoa.h>

ModifierKeys getModifierKeys() {
    NSEventModifierFlags flags = [NSEvent modifierFlags];
    ModifierKeys keys = {
        .shift = (flags & NSEventModifierFlagShift) != 0,
        .option = (flags & NSEventModifierFlagOption) != 0,
        .command = (flags & NSEventModifierFlagCommand) != 0,
        .control = (flags & NSEventModifierFlagControl) != 0,
        .capsLock = (flags & NSEventModifierFlagCapsLock) != 0,
        .fn = (flags & NSEventModifierFlagFunction) != 0
    };
    return keys;
}

const char* getNSHomeDirectory(void) {
    NSString *homeDirString = NSHomeDirectory();
    return [homeDirString UTF8String];
}
