#include "events.h"
#include <glib-unix.h>

typedef struct { Event value; GBytes *payload; } Message;
static GQueue queue;
static GBytes *last;
static gsize queued;

void post(Event event, const char *data, size_t size) {
    if (queue.length >= 8192 || size > 16777216 || queued > 33554432) return;
    Message *m = g_new(Message, 1);
    m->value = event;
    m->payload = g_bytes_new(data, size);
    queued += size;
    g_queue_push_tail(&queue, m);
}

uint64_t ait_now(void) { return g_get_monotonic_time() / 1000; }

static gboolean wake(gpointer p) {
    *(gboolean *)p = TRUE;
    return G_SOURCE_REMOVE;
}

// The timeout is a deadline, not a periodic poll. GTK and the websocket use
// the same main context. Bound the number of sources processed per iteration.
uint64_t ait_wait(int32_t ms, Event *out) {
    gboolean expired = FALSE;
    guint timer = 0;
    g_clear_pointer(&last, g_bytes_unref);
    if (!queue.length && ms > 0) timer = g_timeout_add(ms, wake, &expired);
    for (unsigned i = 0; i < 32 && !queue.length && !expired; ++i)
        if (!g_main_context_iteration(NULL, ms != 0)) break;
    if (timer && !expired) g_source_remove(timer);
    if (!queue.length) { *out = (Event){0}; return 0; }
    Message *m = g_queue_pop_head(&queue);
    *out = m->value;
    last = m->payload;
    g_free(m);
    queued -= g_bytes_get_size(last);
    return g_bytes_get_size(last);
}

void ait_payload(char *dst, size_t n) {
    if (last && n && n == g_bytes_get_size(last))
        memcpy(dst, g_bytes_get_data(last, NULL), n);
}

static gboolean ready(gint fd, GIOCondition condition, gpointer id) {
    // A one-shot descriptor watch must survive a full event queue.
    if (queue.length >= 8192 || queued > 33554432) return G_SOURCE_CONTINUE;
    emit((Event){ .widget = HANDLE(id), .kind = 6, .a = fd, .b = condition }, NULL);
    return G_SOURCE_REMOVE;
}

uint32_t ait_watch(int32_t fd, uint64_t id, int32_t writing) {
    return g_unix_fd_add(fd, G_IO_IN | G_IO_HUP | G_IO_ERR | (writing ? G_IO_OUT : 0),
                         ready, (void *)(uintptr_t)id);
}

void ait_unwatch(uint32_t source) {
    if (source && g_main_context_find_source_by_id(NULL, source)) g_source_remove(source);
}
