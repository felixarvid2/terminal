// Optional OpenGL 3.2 adapter. The ordinary CPU path creates no GL context.
// GDK owns presentation, so input, accessibility and clipping use the same
// widget on both paths. Only changed rows update the retained color texture.
#include "accel.h"
#include <epoxy/gl.h>

static GtkWidget *canvas;
static char *vertex, *fragment;
static gboolean enabled, failed, invalidate;
static GdkGLContext *gl;
static GLuint program, vao, framebuffer, layer, photo;
static GLint rect, straight, limit;
static GdkRectangle clip;
static int width, height, scale;
static GHashTable *runs;
static size_t used;

static void free_run(gpointer value) {
    GLuint texture = GPOINTER_TO_UINT(value);
    glDeleteTextures(1, &texture);
}

static void release_gl(void) {
    if (!gl) return;
    if (program) {
        gdk_gl_context_make_current(gl);
        if (gl == gdk_gl_context_get_current()) {
            g_clear_pointer(&runs, g_hash_table_unref);
            if (photo) glDeleteTextures(1, &photo);
            if (layer) glDeleteTextures(1, &layer);
            if (framebuffer) glDeleteFramebuffers(1, &framebuffer);
            if (vao) glDeleteVertexArrays(1, &vao);
            glDeleteProgram(program);
        }
    }
    if (gl == gdk_gl_context_get_current()) gdk_gl_context_clear_current();
    g_clear_object(&gl);
    program = vao = framebuffer = layer = photo = 0;
    width = height = scale = 0;
    used = 0;
}

void ait_renderer(GtkWidget *widget, int32_t active, BUF(vs), BUF(fs)) {
    if (enabled == !!active && canvas == widget) return;
    release_gl();
    canvas = widget;
    enabled = !!active;
    if (!enabled && g_getenv("AIT_RENDER_INFO")) g_printerr("CPU / Cairo\n");
    failed = FALSE;
    g_clear_pointer(&vertex, g_free);
    g_clear_pointer(&fragment, g_free);
    if (enabled) {
        vertex = g_strndup(vs, vs_len);
        fragment = g_strndup(fs, fs_len);
    }
}

static int fallback(void) {
    release_gl();
    failed = TRUE;
    if (g_getenv("AIT_RENDER_INFO")) g_printerr("OpenGL unavailable. Falling back to Cairo.\n");
    emit((Event){ .kind = 27 }, NULL);
    return -1;
}

static gboolean attach(GLenum kind, const char *source) {
    GLuint shader = glCreateShader(kind);
    if (!shader) return FALSE;
    glShaderSource(shader, 1, &source, NULL);
    glCompileShader(shader);
    GLint ok = 0;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
    if (ok) glAttachShader(program, shader);
    glDeleteShader(shader);
    return ok;
}

static gboolean initialize(void) {
    GdkWindow *window = gtk_widget_get_window(canvas);
    if (!window) return FALSE;
    g_autoptr(GError) error = NULL;
    gl = gdk_window_create_gl_context(window, &error);
    if (!gl) return FALSE;
    gdk_gl_context_set_required_version(gl, 3, 2);
    gdk_gl_context_set_use_es(gl, FALSE);
    if (!gdk_gl_context_realize(gl, &error)) return FALSE;
    gdk_gl_context_make_current(gl);
    if (gl != gdk_gl_context_get_current() || !epoxy_is_desktop_gl() || epoxy_gl_version() < 32)
        return FALSE;
    program = glCreateProgram();
    if (!program || !attach(GL_VERTEX_SHADER, vertex) || !attach(GL_FRAGMENT_SHADER, fragment))
        return FALSE;
    glLinkProgram(program);
    GLint ok = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &ok);
    if (!ok) return FALSE;
    rect = glGetUniformLocation(program, "rect");
    straight = glGetUniformLocation(program, "straight");
    glGetIntegerv(GL_MAX_TEXTURE_SIZE, &limit);
    glGenVertexArrays(1, &vao);
    glGenFramebuffers(1, &framebuffer);
    glGenTextures(1, &layer);
    glGenTextures(1, &photo);
    runs = g_hash_table_new_full(g_bytes_hash, g_bytes_equal, (GDestroyNotify)g_bytes_unref, free_run);
    if (g_getenv("AIT_RENDER_INFO"))
        g_printerr("OpenGL %s / %s\n", glGetString(GL_VERSION), glGetString(GL_RENDERER));
    return rect >= 0 && straight >= 0 && glGetError() == GL_NO_ERROR;
}

static void texture(GLuint name, int w, int h, GLenum format, const void *pixels) {
    glBindTexture(GL_TEXTURE_2D, name);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, format, GL_UNSIGNED_BYTE, pixels);
}

void accel_clear_font(void) { invalidate = TRUE; }

static void clear_runs(void) {
    g_hash_table_remove_all(runs);
    used = 0;
    invalidate = FALSE;
}

int accel_begin(int w, int h, int s) {
    if (!enabled || failed || !gtk_widget_get_realized(canvas)) return -1;
    if (!gl && !initialize()) return fallback();
    gdk_gl_context_make_current(gl);
    if (gl != gdk_gl_context_get_current() || w*s > limit || h*s > limit) return fallback();
    int fresh = w != width || h != height || scale != s;
    if (invalidate || scale != s) clear_runs();
    width = w; height = h; scale = s;
    glActiveTexture(GL_TEXTURE0);
    glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
    if (fresh) {
        texture(layer, w*s, h*s, GL_RGBA, NULL);
        glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, layer, 0);
        if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) return fallback();
    }
    glViewport(0, 0, w*s, h*s);
    glBindVertexArray(vao);
    glUseProgram(program);
    glEnable(GL_BLEND);
    glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
    glEnable(GL_SCISSOR_TEST);
    accel_clip(0,0,w,h);
    if (glGetError() != GL_NO_ERROR) return fallback();
    return fresh;
}

void accel_finish(void) {
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    glFlush();
    if (glGetError() != GL_NO_ERROR) { fallback(); return; }
    gdk_gl_context_clear_current();
}

gboolean accel_present(GtkWidget *widget, cairo_t *target) {
    if (!gl || !layer) return FALSE;
    gdk_cairo_draw_from_gl(target, gtk_widget_get_window(widget), (int)layer, GL_TEXTURE, scale,
                           0, 0, width*scale, height*scale);
    return TRUE;
}

static void scissor(GdkRectangle r) {
    glScissor(r.x*scale, (height-r.y-r.height)*scale, r.width*scale, r.height*scale);
}

void accel_clip(int x, int y, int w, int h) {
    GdkRectangle area = {x,y,w,h}, frame = {0,0,width,height};
    if (!gdk_rectangle_intersect(&frame, &area, &clip)) clip = (GdkRectangle){0};
    scissor(clip);
}

void accel_rect(int x, int y, int w, int h, uint32_t rgb, double alpha) {
    GdkRectangle r = {x,y,w,h};
    if (!gdk_rectangle_intersect(&clip, &r, &r)) return;
    scissor(r);
    glClearColor((rgb >> 16 & 255)*alpha/255., (rgb >> 8 & 255)*alpha/255., (rgb & 255)*alpha/255., alpha);
    glClear(GL_COLOR_BUFFER_BIT);
    scissor(clip);
}

static void quad(GLuint name, int x, int y, int w, int h, int rgba) {
    glBindTexture(GL_TEXTURE_2D, name);
    glUniform1i(straight, rgba);
    glUniform4f(rect, 2.f*x/width - 1.f, 1.f - 2.f*y/height, 2.f*w/width, -2.f*h/height);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
}

void accel_bitmap(int x, int y, int w, int h, int cols, int sw, int sh, const char *pixels) {
    glPixelStorei(GL_UNPACK_ROW_LENGTH, cols);
    texture(photo,sw,sh,GL_RGBA,pixels);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    quad(photo,x,y,w,h,1);
}

void accel_text(int x, int y, int w, int h, uint32_t rgb, uint16_t attrs, BUF(text)) {
    if (w < 1 || h < 1 || w > limit/scale || h > limit/scale) return;
    // Cache the shaped run, including color glyphs and ligatures. A font or
    // display scale change invalidates all runs before the next frame.
    uint32_t head[4] = { (uint32_t)w, (uint32_t)h, rgb, attrs };
    char *bytes = g_malloc(sizeof head + text_len);
    memcpy(bytes, head, sizeof head);
    memcpy(bytes + sizeof head, text, text_len);
    g_autoptr(GBytes) key = g_bytes_new_take(bytes, sizeof head + text_len);
    GLuint id = GPOINTER_TO_UINT(g_hash_table_lookup(runs, key));
    if (!id) {
        size_t cost = (size_t)w*h*scale*scale*4 + sizeof head + text_len;
        if (used + cost > 16*1024*1024 || g_hash_table_size(runs) >= 4096) clear_runs();
        cairo_surface_t *buf = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, w*scale, h*scale);
        cairo_surface_set_device_scale(buf,scale,scale);
        cairo_t *cr = cairo_create(buf);
        draw_text(cr,0,0,w,h,rgb,attrs,text,text_len);
        cairo_destroy(cr);
        cairo_surface_flush(buf);
        glGenTextures(1,&id);
        texture(id,w*scale,h*scale,GL_BGRA,cairo_image_surface_get_data(buf));
        cairo_surface_destroy(buf);
        used += cost;
        g_hash_table_insert(runs,g_bytes_ref(key),GUINT_TO_POINTER(id));
    }
    quad(id,x,y,w,h,0);
}
