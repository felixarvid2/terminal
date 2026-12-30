// Small adapters for GTK's callback, UTF-8 and widget ownership conventions.
#include "events.h"
#include <gtk/gtk.h>
#include <fontconfig/fontconfig.h>

static GtkWidget *canvas;
static GtkIMContext *im;
static GtkCssProvider *css;
static gboolean intercept;
void ait_intercept(int32_t active) { intercept = active; }

static int mods(guint s) {
    return (s & GDK_SHIFT_MASK ? 1 : 0) | (s & GDK_MOD1_MASK ? 2 : 0)
         | (s & GDK_CONTROL_MASK ? 4 : 0) | (s & GDK_SUPER_MASK ? 8 : 0);
}

static void commit(GtkIMContext *ctx, const gchar *text, gpointer data) {
    emit((Event){ .kind = 14 }, text);
}

static gboolean key(GtkWindow *win, GdkEventKey *k, gpointer data) {
    GtkWidget *focus = gtk_window_get_focus(win);
    guint v = k->keyval;
    int m = mods(k->state);
    gboolean down = k->type == GDK_KEY_PRESS;
    if (focus != canvas) {
        if (!down) return FALSE;
        gboolean entry = GTK_IS_ENTRY(focus) || GTK_IS_TEXT_VIEW(focus);
        if (v == GDK_KEY_Escape || v == GDK_KEY_F11 || (m & 5) == 5 ||
            (entry && (v == GDK_KEY_Return || v == GDK_KEY_KP_Enter) && (GTK_IS_ENTRY(focus) || !(m & 1))) ||
            (entry && (v == GDK_KEY_Up || v == GDK_KEY_Down) && GTK_IS_ENTRY(focus))) {
            emit((Event){ .kind = 12, .widget = HANDLE(focus), .a = v, .b = gdk_keyval_to_unicode(v),
                          .mods = m, .d = 1 }, gdk_keyval_name(v));
            return TRUE;
        }
        return FALSE;
    }
    if (!intercept && !k->is_modifier && !(m & 14) && (v < GDK_KEY_KP_Space || v > GDK_KEY_KP_Equal) &&
        (v >= GDK_KEY_dead_grave || v == GDK_KEY_Multi_key || gdk_keyval_to_unicode(v) >= 32) &&
        gtk_im_context_filter_keypress(im, k)) return TRUE;
    if (k->is_modifier) return FALSE;
    emit((Event){ .kind = down ? 12 : 13, .widget = HANDLE(focus), .a = v,
                  .b = gdk_keyval_to_unicode(v), .c = gdk_keyval_to_unicode(gdk_keyval_to_lower(v)),
                  .mods = m }, gdk_keyval_name(v));
    return TRUE;
}

static gboolean focus_changed(GtkWidget *widget, GdkEventFocus *ev, gpointer data) {
    if (widget == canvas) {
        if (ev->in) gtk_im_context_focus_in(im);
        else gtk_im_context_focus_out(im);
    }
    emit((Event){ .kind = 15, .a = ev->in, .widget = HANDLE(widget) }, NULL);
    return FALSE;
}

static gboolean closing(GtkWidget *w, GdkEvent *ev, gpointer data) {
    emit((Event){ .kind = 10 }, NULL);
    return TRUE;
}

static void action(GtkWidget *w, gpointer data) {
    emit((Event){ .kind = 11, .widget = HANDLE(w) }, g_object_get_data(G_OBJECT(w), "ait-action"));
}

static void changed(GtkEntry *e, gpointer data) {
    emit((Event){ .kind = 16, .widget = HANDLE(e) }, gtk_entry_get_text(e));
}

static gboolean pointer(GtkWidget *w, GdkEventButton *e, gpointer data) {
    int clicks = e->type == GDK_2BUTTON_PRESS ? 2 : e->type == GDK_3BUTTON_PRESS ? 3 : 1;
    if (e->type == GDK_BUTTON_PRESS) gtk_widget_grab_focus(w);
    emit((Event){ .kind = e->type == GDK_BUTTON_RELEASE ? 21 : 20, .a = e->x, .b = e->y,
                  .c = e->button, .d = clicks, .mods = mods(e->state) }, NULL);
    return TRUE;
}

static gboolean motion(GtkWidget *w, GdkEventMotion *e, gpointer data) {
    int pressed = e->state & GDK_BUTTON1_MASK ? 1 : e->state & GDK_BUTTON2_MASK ? 2 :
                  e->state & GDK_BUTTON3_MASK ? 3 : 0;
    emit((Event){ .kind = 22, .a = e->x, .b = e->y, .c = pressed, .mods = mods(e->state) }, NULL);
    return TRUE;
}

static gboolean scroll(GtkWidget *w, GdkEventScroll *e, gpointer data) {
    static double pending;
    int lines = 0;
    if (e->direction == GDK_SCROLL_SMOOTH) {
        pending -= 3 * e->delta_y;
        lines = (int)pending;
        pending -= lines;
    } else if (e->direction == GDK_SCROLL_UP) lines = 3;
    else if (e->direction == GDK_SCROLL_DOWN) lines = -3;
    if (lines) emit((Event){ .kind = 23, .a = e->x, .b = e->y, .c = lines, .mods = mods(e->state) }, NULL);
    return TRUE;
}

// The accessibility buffer is read-only. Negotiate the drop here so GTK
// doesn't try to insert data into that buffer or move the terminal's caret.
static gboolean drag_motion(GtkWidget *w, GdkDragContext *ctx, int x, int y, guint time, gpointer unused) {
    GdkAtom target = gtk_drag_dest_find_target(w, ctx, NULL);
    gdk_drag_status(ctx, target == GDK_NONE ? 0 : GDK_ACTION_COPY, time);
    return TRUE;
}

static gboolean drag_drop(GtkWidget *w, GdkDragContext *ctx, int x, int y, guint time, gpointer unused) {
    GdkAtom target = gtk_drag_dest_find_target(w, ctx, NULL);
    if (target == GDK_NONE) return FALSE;
    gtk_drag_get_data(w, ctx, target, time);
    return TRUE;
}

static void drop(GtkWidget *w, GdkDragContext *ctx, int x, int y, GtkSelectionData *d, guint info, guint time, gpointer unused) {
    g_signal_stop_emission_by_name(w, "drag-data-received");
    gboolean ok = FALSE;
    if (gtk_selection_data_get_length(d) > 1024*1024) {
        emit((Event){ .kind = 24, .a = x, .b = y, .c = -1 }, NULL);
    } else if (info == 1) {
        g_auto(GStrv) uris = gtk_selection_data_get_uris(d);
        if (uris) {
            g_autofree char *text = g_strjoinv("\n", uris);
            emit((Event){ .kind = 24, .a = x, .b = y, .c = 1 }, text);
            ok = TRUE;
        }
    } else {
        g_autofree guchar *text = gtk_selection_data_get_text(d);
        if (text) { emit((Event){ .kind = 24, .a = x, .b = y }, (char *)text); ok = TRUE; }
    }
    gtk_drag_finish(ctx, ok, FALSE, time);
}

static void allocated(GtkWidget *w, GtkAllocation *size, gpointer data) {
    emit((Event){ .kind = 17, .a = size->width, .b = size->height, .c = gtk_widget_get_scale_factor(w) }, NULL);
}
static void realized(GtkWidget *w, gpointer data) {
    gtk_im_context_set_client_window(im, gtk_widget_get_window(w));
}

static void scheme_changed(GObject *settings, GParamSpec *param, gpointer data) {
    emit((Event){ .kind = 18 }, NULL);
}

int32_t ait_dark(void) {
    g_autofree char *name = NULL;
    gboolean dark = FALSE;
    g_object_get(gtk_settings_get_default(), "gtk-theme-name", &name, "gtk-application-prefer-dark-theme", &dark, NULL);
    return dark || (name && (strstr(name, "dark") || strstr(name, "Dark")));
}

uint64_t ait_window(BUF(fontdir)) {
    g_set_prgname("lfs.ainative.Terminal.Blood");
    g_set_application_name("AI Terminal · Blood");
    if (!gtk_init_check(NULL, NULL)) return 0;
    STRING(fontdir);
    FcConfigAppFontAddDir(FcConfigGetCurrent(), (const FcChar8 *)fontdir_s);
    GtkWidget *w = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_icon_name(GTK_WINDOW(w), "lfs.ainative.Terminal.Blood");
    GdkScreen *screen = gtk_widget_get_screen(w);
    GdkVisual *rgba = gdk_screen_get_rgba_visual(screen);
    if (rgba) gtk_widget_set_visual(w, rgba);
    css = gtk_css_provider_new();
    gtk_style_context_add_provider_for_screen(screen, GTK_STYLE_PROVIDER(css), GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
    g_signal_connect(w, "delete-event", G_CALLBACK(closing), NULL);
    g_signal_connect(w, "key-press-event", G_CALLBACK(key), NULL);
    g_signal_connect(w, "key-release-event", G_CALLBACK(key), NULL);
    g_signal_connect(w, "focus-in-event", G_CALLBACK(focus_changed), NULL);
    g_signal_connect(w, "focus-out-event", G_CALLBACK(focus_changed), NULL);
    g_signal_connect(gtk_settings_get_default(), "notify::gtk-theme-name", G_CALLBACK(scheme_changed), NULL);
    return HANDLE(w);
}

// The accessible text mirrors a grid sized by the window. Measuring that
// text for layout would feed full-width TUI output back into PTY resizes.
typedef struct { GtkTextView parent; } AitCanvas;
typedef struct { GtkTextViewClass parent; } AitCanvasClass;
G_DEFINE_TYPE(AitCanvas, ait_canvas, GTK_TYPE_TEXT_VIEW)

static void canvas_preferred_size(GtkWidget *widget, gint *minimum, gint *natural) {
    // The explicit size request in window.blood sets the minimum instead.
    *minimum = *natural = 0;
}

static void ait_canvas_class_init(AitCanvasClass *klass) {
    GtkWidgetClass *widget = GTK_WIDGET_CLASS(klass);
    widget->get_preferred_width = canvas_preferred_size;
    widget->get_preferred_height = canvas_preferred_size;
}

static void ait_canvas_init(AitCanvas *self) {}

extern gboolean ait_paint(GtkWidget *, cairo_t *, gpointer);
uint64_t ait_canvas(void) {
    // A read-only GtkTextView supplies a complete AtkText interface to
    // assistive technology. The terminal still paints the whole grid.
    canvas = g_object_new(ait_canvas_get_type(), NULL);
    GtkTextView *view = GTK_TEXT_VIEW(canvas);
    gtk_text_view_set_editable(view, FALSE);
    gtk_text_view_set_cursor_visible(view, FALSE);
    gtk_text_view_set_monospace(view, TRUE);
    gtk_text_view_set_accepts_tab(view, FALSE);
    gtk_text_view_set_left_margin(view, 6);
    gtk_text_view_set_top_margin(view, 5);
    gtk_widget_set_app_paintable(canvas, TRUE);
    im = gtk_im_multicontext_new();
    g_signal_connect(im, "commit", G_CALLBACK(commit), NULL);
    g_signal_connect(canvas, "realize", G_CALLBACK(realized), NULL);
    gtk_widget_set_can_focus(canvas, TRUE);
    gtk_widget_add_events(canvas, GDK_BUTTON_PRESS_MASK | GDK_BUTTON_RELEASE_MASK | GDK_POINTER_MOTION_MASK |
                          GDK_SCROLL_MASK | GDK_SMOOTH_SCROLL_MASK | GDK_FOCUS_CHANGE_MASK);
    g_signal_connect(canvas, "focus-in-event", G_CALLBACK(focus_changed), NULL);
    g_signal_connect(canvas, "focus-out-event", G_CALLBACK(focus_changed), NULL);
    g_signal_connect(canvas, "button-press-event", G_CALLBACK(pointer), NULL);
    g_signal_connect(canvas, "button-release-event", G_CALLBACK(pointer), NULL);
    g_signal_connect(canvas, "motion-notify-event", G_CALLBACK(motion), NULL);
    g_signal_connect(canvas, "scroll-event", G_CALLBACK(scroll), NULL);
    g_signal_connect(canvas, "draw", G_CALLBACK(ait_paint), NULL);
    g_signal_connect(canvas, "size-allocate", G_CALLBACK(allocated), NULL);
    gtk_drag_dest_set(canvas, 0, NULL, 0, GDK_ACTION_COPY);
    GtkTargetList *targets = gtk_target_list_new(NULL, 0);
    gtk_target_list_add_uri_targets(targets, 1);
    gtk_target_list_add_text_targets(targets, 2);
    gtk_drag_dest_set_target_list(canvas, targets);
    gtk_target_list_unref(targets);
    g_signal_connect(canvas, "drag-motion", G_CALLBACK(drag_motion), NULL);
    g_signal_connect(canvas, "drag-drop", G_CALLBACK(drag_drop), NULL);
    g_signal_connect(canvas, "drag-data-received", G_CALLBACK(drop), NULL);
    AtkObject *a = gtk_widget_get_accessible(canvas);
    atk_object_set_role(a, ATK_ROLE_TERMINAL);
    atk_object_set_name(a, "Terminal");
    return HANDLE(canvas);
}

void ait_theme(BUF(style)) {
    gtk_css_provider_load_from_data(css, style, style_len, NULL);
}

void ait_im_cursor(int x, int y, int w, int h) {
    GdkRectangle area = {x, y, w, h};
    gtk_im_context_set_cursor_location(im, &area);
}

void ait_pointer(BUF(name)) {
    if (!gtk_widget_get_realized(canvas)) return;
    STRING(name);
    GdkDisplay *d = gtk_widget_get_display(canvas);
    g_autoptr(GdkCursor) c = !strcmp(name_s, "none") ? gdk_cursor_new_for_display(d, GDK_BLANK_CURSOR)
                                                      : gdk_cursor_new_from_name(d, name_s);
    gdk_window_set_cursor(gtk_widget_get_window(canvas), c);
}

void ait_class(GtkWidget *w, BUF(name), int32_t add) {
    STRING(name);
    GtkStyleContext *s = gtk_widget_get_style_context(w);
    if (add) gtk_style_context_add_class(s, name_s);
    else gtk_style_context_remove_class(s, name_s);
}

void ait_tip(GtkWidget *w, BUF(tip)) {
    STRING(tip);
    gtk_widget_set_tooltip_text(w, tip_s);
    atk_object_set_name(gtk_widget_get_accessible(w), tip_s);
}

void ait_readable(GtkWidget *w, int start, int count, BUF(text), int caret) {
    GtkTextBuffer *buf = gtk_text_view_get_buffer(GTK_TEXT_VIEW(w));
    GtkTextIter a, b;
    gtk_text_buffer_get_iter_at_offset(buf, &a, start);
    if (count > 0) {
        gtk_text_buffer_get_iter_at_offset(buf, &b, start + count);
        gtk_text_buffer_delete(buf, &a, &b);
    }
    if (text_len) gtk_text_buffer_insert(buf, &a, text, (int)text_len);
    gtk_text_buffer_get_iter_at_offset(buf, &a, caret);
    gtk_text_buffer_place_cursor(buf, &a);
}

void ait_set_text(GtkWidget *w, BUF(text)) {
    STRING(text);
    if (GTK_IS_LABEL(w)) gtk_label_set_text(GTK_LABEL(w), text_s);
    else if (GTK_IS_ENTRY(w)) gtk_entry_set_text(GTK_ENTRY(w), text_s);
    else if (GTK_IS_TEXT_VIEW(w)) gtk_text_buffer_set_text(gtk_text_view_get_buffer(GTK_TEXT_VIEW(w)), text_s, -1);
    else if (GTK_IS_WINDOW(w)) gtk_window_set_title(GTK_WINDOW(w), text_s);
    else if (GTK_IS_BUTTON(w)) gtk_button_set_label(GTK_BUTTON(w), text_s);
}

uint64_t ait_get_text(GtkWidget *w, char *out, size_t cap) {
    g_autofree char *owned = NULL;
    const char *s = "";
    if (GTK_IS_ENTRY(w)) s = gtk_entry_get_text(GTK_ENTRY(w));
    else if (GTK_IS_TEXT_VIEW(w)) {
        GtkTextBuffer *b = gtk_text_view_get_buffer(GTK_TEXT_VIEW(w));
        GtkTextIter a, z;
        gtk_text_buffer_get_bounds(b, &a, &z);
        s = owned = gtk_text_buffer_get_text(b, &a, &z, FALSE);
    }
    size_t n = strlen(s);
    if (n <= cap && n) memcpy(out, s, n);
    return n;
}

uint64_t ait_button(BUF(label), BUF(code), int32_t icon) {
    STRING(label);
    STRING(code);
    GtkWidget *w = icon ? gtk_button_new_from_icon_name(label_s, GTK_ICON_SIZE_BUTTON) :
                          gtk_button_new_with_label(label_s);
    gtk_widget_set_focus_on_click(w, FALSE);
    if (!icon) gtk_label_set_ellipsize(GTK_LABEL(gtk_bin_get_child(GTK_BIN(w))), PANGO_ELLIPSIZE_END);
    g_object_set_data_full(G_OBJECT(w), "ait-action", g_strdup(code_s), g_free);
    g_signal_connect(w, "clicked", G_CALLBACK(action), NULL);
    return HANDLE(w);
}

static gboolean label_selection(GtkLabel *label, GdkEventButton *e, gpointer data) {
    int a, b;
    if (e->button == 1 && gtk_label_get_selection_bounds(label, &a, &b)) {
        const char *s = gtk_label_get_text(label);
        const char *lo = g_utf8_offset_to_pointer(s, MIN(a, b));
        const char *hi = g_utf8_offset_to_pointer(s, MAX(a, b));
        if (hi > lo) post((Event){ .kind = 26 }, lo, hi - lo);
    }
    return FALSE;
}

uint64_t ait_label(BUF(text), int32_t wrap) {
    STRING(text);
    GtkWidget *w = gtk_label_new(text_s);
    gtk_label_set_xalign(GTK_LABEL(w), 0);
    if (wrap) {
        gtk_label_set_line_wrap(GTK_LABEL(w), TRUE);
        gtk_label_set_line_wrap_mode(GTK_LABEL(w), PANGO_WRAP_WORD_CHAR);
        gtk_label_set_selectable(GTK_LABEL(w), TRUE);
        g_signal_connect(w, "button-release-event", G_CALLBACK(label_selection), NULL);
        gtk_label_set_max_width_chars(GTK_LABEL(w), 1);
    } else gtk_label_set_ellipsize(GTK_LABEL(w), PANGO_ELLIPSIZE_END);
    return HANDLE(w);
}

uint64_t ait_input(BUF(hint), int32_t multi) {
    STRING(hint);
    GtkWidget *w = multi ? gtk_text_view_new() : gtk_entry_new();
    if (multi) {
        gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(w), GTK_WRAP_WORD_CHAR);
        gtk_text_view_set_accepts_tab(GTK_TEXT_VIEW(w), FALSE);
        gtk_text_view_set_left_margin(GTK_TEXT_VIEW(w), 9);
        gtk_text_view_set_right_margin(GTK_TEXT_VIEW(w), 9);
        gtk_text_view_set_top_margin(GTK_TEXT_VIEW(w), 8);
        gtk_text_view_set_bottom_margin(GTK_TEXT_VIEW(w), 8);
    } else {
        gtk_entry_set_placeholder_text(GTK_ENTRY(w), hint_s);
        g_signal_connect(w, "changed", G_CALLBACK(changed), NULL);
    }
    atk_object_set_name(gtk_widget_get_accessible(w), hint_s);
    return HANDLE(w);
}

void ait_empty(GtkContainer *w) {
    GList *all = gtk_container_get_children(w);
    for (GList *p = all; p; p = p->next) gtk_widget_destroy(GTK_WIDGET(p->data));
    g_list_free(all);
}

uint64_t ait_scroll(GtkWidget *child, int32_t horizontal) {
    GtkWidget *w = gtk_scrolled_window_new(NULL, NULL);
    gtk_scrolled_window_set_policy(GTK_SCROLLED_WINDOW(w), horizontal ? GTK_POLICY_AUTOMATIC : GTK_POLICY_NEVER,
                                   horizontal ? GTK_POLICY_NEVER : GTK_POLICY_AUTOMATIC);
    gtk_container_add(GTK_CONTAINER(w), child);
    gtk_widget_show(child);
    return HANDLE(w);
}

static gboolean scroll_bottom(gpointer data) {
    GtkAdjustment *v = gtk_scrolled_window_get_vadjustment(data);
    if (v) gtk_adjustment_set_value(v, gtk_adjustment_get_upper(v) - gtk_adjustment_get_page_size(v));
    return G_SOURCE_REMOVE;
}

void ait_bottom(GtkWidget *scroll) {
    g_idle_add_full(G_PRIORITY_LOW, scroll_bottom, g_object_ref(scroll), g_object_unref);
}

void ait_clipboard(BUF(text), int32_t primary) {
    GtkClipboard *cb = gtk_clipboard_get(primary ? GDK_SELECTION_PRIMARY : GDK_SELECTION_CLIPBOARD);
    if (text_len && text_len <= G_MAXINT) gtk_clipboard_set_text(cb, text, (int)text_len);
}

static void clipboard_received(GtkClipboard *cb, const char *text, gpointer token) {
    if (text) emit((Event){ .kind = 25, .widget = HANDLE(token) }, text);
}

void ait_paste(int32_t primary, uint64_t id) {
    GtkClipboard *cb = gtk_clipboard_get(primary ? GDK_SELECTION_PRIMARY : GDK_SELECTION_CLIPBOARD);
    gtk_clipboard_request_text(cb, clipboard_received, (gpointer)(uintptr_t)id);
}

void ait_open_uri(GtkWindow *parent, BUF(uri)) {
    STRING(uri);
    gtk_show_uri_on_window(parent, uri_s, GDK_CURRENT_TIME, NULL);
}

void ait_markup(GtkLabel *label, BUF(markup)) {
    STRING(markup);
    gtk_label_set_markup(label, markup_s);
}

uint64_t ait_item(BUF(title), BUF(action_id), BUF(detail)) {
    GtkWidget *w = (GtkWidget *)(uintptr_t)ait_button(title, title_len, action_id, action_id_len, 0);
    GtkWidget *old = gtk_bin_get_child(GTK_BIN(w));
    gtk_widget_destroy(old);
    GtkWidget *row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 12);
    GtkWidget *primary = (GtkWidget *)(uintptr_t)ait_label(title, title_len, 0);
    gtk_box_pack_start(GTK_BOX(row), primary, TRUE, TRUE, 0);
    if (detail_len) {
        GtkWidget *hint = (GtkWidget *)(uintptr_t)ait_label(detail, detail_len, 0);
        gtk_style_context_add_class(gtk_widget_get_style_context(hint), "dim");
        gtk_box_pack_end(GTK_BOX(row), hint, FALSE, TRUE, 0);
    }
    gtk_container_add(GTK_CONTAINER(w), row);
    gtk_widget_show_all(row);
    STRING(title);
    atk_object_set_name(gtk_widget_get_accessible(w), title_s);
    gtk_style_context_add_class(gtk_widget_get_style_context(w), "item");
    return HANDLE(w);
}

void ait_reveal(GtkScrolledWindow *scroll, GtkWidget *row) {
    GtkAdjustment *v = gtk_scrolled_window_get_vadjustment(scroll);
    if (!v) return;
    if (!row) {
        gtk_adjustment_set_value(v, 0);
        return;
    }
    GtkAllocation rect;
    gtk_widget_get_allocation(row, &rect);
    gtk_adjustment_clamp_page(v, rect.y, rect.y + rect.height);
}
