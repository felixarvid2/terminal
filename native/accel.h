#pragma once
#include "events.h"
#include <gtk/gtk.h>

// Both renderers accept the same top-left logical coordinates and retained
// dirty rows. Only the OpenGL adapter deals in physical framebuffer pixels.
int accel_begin(int w, int h, int scale);
void accel_finish(void);
gboolean accel_present(GtkWidget *widget, cairo_t *target);
void accel_clip(int x, int y, int w, int h);
void accel_rect(int x, int y, int w, int h, uint32_t rgb, double alpha);
void accel_bitmap(int x, int y, int w, int h, int cols, int sw, int sh, const char *pixels);
void accel_text(int x, int y, int w, int h, uint32_t rgb, uint16_t attrs, BUF(text));
void accel_clear_font(void);
void draw_text(cairo_t *cr, int x, int y, int w, int h, uint32_t rgb, uint16_t attrs, BUF(text));
