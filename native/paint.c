// A retained CPU surface. The Blood renderer supplies only changed terminal rows.
#include "accel.h"
#include <gtk/gtk.h>
#include <math.h>

static cairo_surface_t *surface;
static cairo_t *cr;
static gboolean accelerated;
static PangoLayout *fonts[4];
static int width, height, scale;

gboolean ait_paint(GtkWidget *w, cairo_t *target, gpointer data) {
    if (accelerated && accel_present(w, target)) return TRUE;
    if (surface) {
        cairo_set_source_surface(target, surface, 0, 0);
        cairo_paint(target);
    }
    return TRUE;
}

void ait_font(GtkWidget *w, BUF(family), double pt, double spacing, int32_t liga, int32_t *cw, int32_t *ch) {
    accel_clear_font();
    STRING(family);
    g_autoptr(PangoFontDescription) desc = pango_font_description_new();
    pango_font_description_set_family(desc, family_s);
    pango_font_description_set_size(desc, (int)round(pt * PANGO_SCALE));
    for (int i = 0; i < 4; ++i) {
        g_clear_object(&fonts[i]);
        PangoLayout *l = fonts[i] = gtk_widget_create_pango_layout(w, "0000000000");
        pango_font_description_set_weight(desc, i & 1 ? PANGO_WEIGHT_BOLD : PANGO_WEIGHT_NORMAL);
        pango_font_description_set_style(desc, i & 2 ? PANGO_STYLE_ITALIC : PANGO_STYLE_NORMAL);
        pango_layout_set_font_description(l, desc);
        pango_layout_set_single_paragraph_mode(l, TRUE);
        pango_layout_set_auto_dir(l, FALSE);
        PangoAttrList *list = pango_attr_list_new();
        pango_attr_list_insert(list, pango_attr_font_features_new(liga ? "liga=1,calt=1,kern=0" : "liga=0,calt=0,kern=0"));
        pango_layout_set_attributes(l, list);
        pango_attr_list_unref(list);
    }
    int x, y;
    pango_layout_get_pixel_size(fonts[0], &x, &y);
    *cw = MAX(1, (x + 5) / 10);
    *ch = MAX(1, (int)ceil(y * spacing));
}

int32_t ait_begin(int32_t w, int32_t h, int32_t s) {
    if (w < 1 || h < 1 || s < 1 || s > 8 || w > 16384 / s || h > 16384 / s ||
        (int64_t)w*h*s*s > 64000000) return -1;
    int result = accel_begin(w,h,s);
    accelerated = result >= 0;
    if (accelerated) {
        g_clear_pointer(&surface, cairo_surface_destroy);
        return result;
    }
    int changed = !surface || width != w || height != h || scale != s;
    if (changed) {
        if (surface) cairo_surface_destroy(surface);
        width = w; height = h; scale = s;
        surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, w*s, h*s);
        cairo_surface_set_device_scale(surface, s, s);
    }
    cr = cairo_create(surface);
    return changed;
}

void ait_finish(GtkWidget *w) {
    if (accelerated) accel_finish();
    else {
        cairo_destroy(cr);
        cr = NULL;
    }
    gtk_widget_queue_draw(w);
}

void ait_clip(int x, int y, int w, int h) {
    if (accelerated) { accel_clip(x,y,w,h); return; }
    cairo_reset_clip(cr);
    cairo_rectangle(cr, x, y, w, h);
    cairo_clip(cr);
}

static inline void color(cairo_t *cr, uint32_t rgb, double alpha) {
    cairo_set_source_rgba(cr, (rgb >> 16 & 255) / 255., (rgb >> 8 & 255) / 255., (rgb & 255) / 255., alpha);
}

void ait_rect(int x, int y, int w, int h, uint32_t rgb, double alpha) {
    if (w <= 0 || h <= 0) return;
    if (accelerated) { accel_rect(x,y,w,h,rgb,alpha); return; }
    cairo_set_operator(cr, CAIRO_OPERATOR_SOURCE);
    color(cr, rgb, alpha);
    cairo_rectangle(cr, x, y, w, h);
    cairo_fill(cr);
    cairo_set_operator(cr, CAIRO_OPERATOR_OVER);
}

void ait_glyphs(int x, int y, int w, int h, uint32_t rgb, uint16_t attrs, BUF(text)) {
    if (!text_len || text_len > G_MAXINT || w <= 0 || h <= 0) return;
    if (accelerated) accel_text(x,y,w,h,rgb,attrs,text,text_len);
    else draw_text(cr,x,y,w,h,rgb,attrs,text,text_len);
}

void draw_text(cairo_t *cr, int x, int y, int w, int h, uint32_t rgb, uint16_t attrs, BUF(text)) {
    PangoLayout *l = fonts[(attrs & 1) | ((attrs & 4) >> 1)];
    pango_layout_set_text(l, text, (int)text_len);
    int tw, th;
    pango_layout_get_pixel_size(l, &tw, &th);
    color(cr, rgb, attrs & 2 ? .65 : 1);
    cairo_save(cr);
    cairo_rectangle(cr, x, y, w, h);
    cairo_clip(cr);
    cairo_translate(cr, x, y + (h - th) / 2);
    // Keep cells aligned in fallback fonts, including emoji and wide text.
    if (tw > 0 && tw != w) cairo_scale(cr, CLAMP((double)w / tw, .25, 2.), 1);
    cairo_move_to(cr, 0, 0);
    pango_cairo_show_layout(cr, l);
    cairo_restore(cr);
}

void ait_bitmap(int x, int y, int w, int h, int cols, int rows, int sx, int sy, int sw, int sh, BUF(pixels)) {
    if (sx < 0 || sy < 0 || sw < 1 || sh < 1 || sw > cols || sh > rows || sx > cols-sw || sy > rows-sh ||
        cols <= 0 || rows <= 0 || cols > 16384 || rows > 16384 ||
        pixels_len != (size_t)cols * rows * 4 || w <= 0 || h <= 0) return;
    if (accelerated) {
        accel_bitmap(x,y,w,h,cols,sw,sh,pixels + 4*(sy*cols+sx));
        return;
    }
    GdkPixbuf *pix = gdk_pixbuf_new_from_data((const guchar *)pixels + 4*(sy*cols+sx), GDK_COLORSPACE_RGB, TRUE, 8,
                                               sw, sh, cols*4, NULL, NULL);
    if (!pix) return;
    cairo_save(cr);
    cairo_translate(cr, x, y);
    cairo_scale(cr, (double)w / sw, (double)h / sh);
    gdk_cairo_set_source_pixbuf(cr, pix, 0, 0);
    cairo_pattern_set_extend(cairo_get_source(cr), CAIRO_EXTEND_PAD);
    cairo_paint(cr);
    cairo_restore(cr);
    g_object_unref(pix);
}
