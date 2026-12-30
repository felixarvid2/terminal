// Event bridge for GLib callbacks. Blood owns all application state.
#pragma once
#include <glib.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    uint64_t widget;
    int32_t kind, a, b, c, d, mods;
} Event;

#define BUF(name) const char *name, size_t name##_len
#define STRING(name) g_autofree char *name##_s = g_strndup(name ? name : "", name##_len)
#define HANDLE(p) ((uint64_t)(uintptr_t)(p))

void post(Event event, const char *data, size_t size);
static inline void emit(Event event, const char *text) {
    post(event, text, text ? strlen(text) : 0);
}
