// libsoup transport only. Session IDs, JSON-RPC, consent and redaction live in Blood.
#include "events.h"
#include <libsoup/soup.h>

static SoupSession *session;
static SoupWebsocketConnection *ws;
static GCancellable *opening;
static uint32_t generation;

static void message(SoupWebsocketConnection *conn, gint type, GBytes *bytes, gpointer unused) {
    if (conn != ws || type != SOUP_WEBSOCKET_DATA_TEXT) return;
    gsize n;
    const char *data = g_bytes_get_data(bytes, &n);
    post((Event){ .kind = 2, .widget = generation }, data, n);
}

static void closed(SoupWebsocketConnection *conn, gpointer unused) {
    if (conn == ws) emit((Event){ .kind = 3, .widget = generation }, "WebSocket closed");
}

static void connected(GObject *source, GAsyncResult *result, gpointer token) {
    g_autoptr(GError) error = NULL;
    SoupWebsocketConnection *conn = soup_session_websocket_connect_finish(
        SOUP_SESSION(source), result, &error);
    if (GPOINTER_TO_UINT(token) != generation) {
        g_clear_object(&conn);
        return;
    }
    g_clear_object(&opening);
    if (!conn) {
        emit((Event){ .kind = 3, .widget = generation }, "Cannot reach goose. Check the address and X-Secret-Key.");
        return;
    }
    ws = conn;
    soup_websocket_connection_set_max_incoming_payload_size(ws, 16u << 20);
    g_signal_connect(ws, "message", G_CALLBACK(message), NULL);
    g_signal_connect(ws, "closed", G_CALLBACK(closed), NULL);
    emit((Event){ .kind = 1, .widget = generation }, NULL);
}

void ait_ws_close(void) {
    ++generation;
    if (opening) g_cancellable_cancel(opening);
    g_clear_object(&opening);
    if (ws) {
        SoupWebsocketConnection *old = ws;
        ws = NULL;
        if (soup_websocket_connection_get_state(old) == SOUP_WEBSOCKET_STATE_OPEN)
            soup_websocket_connection_close(old, SOUP_WEBSOCKET_CLOSE_NORMAL, NULL);
        g_object_unref(old);
    }
    if (session) soup_session_abort(session);
    g_clear_object(&session);
}

uint64_t ait_ws_open(BUF(url), BUF(key)) {
    STRING(url);
    STRING(key);
    ait_ws_close();
    g_autoptr(SoupMessage) msg = soup_message_new("GET", url_s);
    if (!msg || !key_len || key_len > 8192 || strpbrk(key_s, "\r\n")) return 0;
    // The local secret must never follow an HTTP redirect or a system proxy.
    soup_message_add_flags(msg, SOUP_MESSAGE_NO_REDIRECT);
    soup_message_headers_replace(soup_message_get_request_headers(msg), "X-Secret-Key", key_s);
    session = soup_session_new();
    g_autoptr(GProxyResolver) direct = g_simple_proxy_resolver_new(NULL, NULL);
    soup_session_set_proxy_resolver(session, direct);
    soup_session_set_timeout(session, 10);
    opening = g_cancellable_new();
    soup_session_websocket_connect_async(session, msg, NULL, NULL, G_PRIORITY_DEFAULT,
                                         opening, connected, GUINT_TO_POINTER(generation));
    return generation;
}

int32_t ait_ws_send(BUF(text)) {
    if (!ws || soup_websocket_connection_get_state(ws) != SOUP_WEBSOCKET_STATE_OPEN) return 0;
    STRING(text);
    soup_websocket_connection_send_text(ws, text_s);
    return 1;
}
