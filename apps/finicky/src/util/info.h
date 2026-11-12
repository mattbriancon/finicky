#ifndef INFO_H
#define INFO_H

#include <stdbool.h>

typedef struct {
    bool shift;
    bool option;
    bool command;
    bool control;
    bool capsLock;
    bool fn;
} ModifierKeys;

ModifierKeys getModifierKeys(void);
const char* getNSHomeDirectory(void);

#endif /* INFO_H */
