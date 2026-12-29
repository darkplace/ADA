#include <errno.h>
#include <stdint.h>
#include <stdio.h>

#include <glib/gstdio.h>
#include <gtk/gtk.h>
#include <webkit2/webkit2.h>

#define TIMEOUT_MS 15000

typedef struct {
    GMainLoop *loop;
    WebKitWebView *view;
    const char *outdir;
    uint32_t frames;
    uint32_t start;
    uint32_t completed;
    guint timeout;
    gboolean loaded;
    gboolean ready;
    gboolean failed;
} Render;

static void fail(Render *render, const char *message)
{
    if (!render->failed)
        g_printerr("ada-render: %s\n", message);
    render->failed = TRUE;
    g_main_loop_quit(render->loop);
}

static gboolean on_timeout(gpointer data)
{
    Render *render = data;
    render->timeout = 0;
    fail(render, render->ready ? "timed out rendering a frame (15 s)"
                              : "timed out waiting for the HTML to load and window.__ready (15 s)");
    return G_SOURCE_REMOVE;
}

static void stop_timeout(Render *render)
{
    if (render->timeout != 0) {
        g_source_remove(render->timeout);
        render->timeout = 0;
    }
}

static void next_frame(Render *render);

static cairo_status_t write_png(void *data, const unsigned char *bytes, unsigned int length)
{
    return fwrite(bytes, 1, length, data) == length ? CAIRO_STATUS_SUCCESS : CAIRO_STATUS_WRITE_ERROR;
}

static gboolean save_png(Render *render, cairo_surface_t *surface)
{
    g_autofree char *filename = g_strdup_printf("frame-%04u.png", render->completed + 1);
    g_autofree char *path = g_build_filename(render->outdir, filename, NULL);
    FILE *output = g_fopen(path, "wbx");
    if (!output) {
        g_autofree char *reason = g_strdup_printf("cannot create %s: %s", path, g_strerror(errno));
        fail(render, reason);
        return FALSE;
    }

    cairo_status_t status = cairo_surface_write_to_png_stream(surface, write_png, output);
    int closed = fclose(output);
    if (status != CAIRO_STATUS_SUCCESS || closed != 0) {
        const char *detail = closed != 0 ? g_strerror(errno) : cairo_status_to_string(status);
        g_autofree char *reason = g_strdup_printf("cannot write %s: %s", path, detail);
        g_unlink(path);
        fail(render, reason);
        return FALSE;
    }
    return TRUE;
}

static void snapshot_finished(GObject *object, GAsyncResult *result, gpointer data)
{
    Render *render = data;
    g_autoptr(GError) error = NULL;
    cairo_surface_t *surface = webkit_web_view_get_snapshot_finish(WEBKIT_WEB_VIEW(object), result, &error);
    if (!surface) {
        fail(render, error ? error->message : "WebKit did not return a snapshot");
        return;
    }

    gboolean saved = !render->failed && save_png(render, surface);
    cairo_surface_destroy(surface);
    if (!saved)
        return;

    stop_timeout(render);
    ++render->completed;
    g_print("frame %u/%u\n", render->completed, render->frames);
    fflush(stdout);
    if (render->completed == render->frames)
        g_main_loop_quit(render->loop);
    else
        next_frame(render);
}

static void frame_finished(GObject *object, GAsyncResult *result, gpointer data)
{
    Render *render = data;
    g_autoptr(GError) error = NULL;
    g_autoptr(JSCValue) value =
        webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(object), result, &error);
    if (!value) {
        fail(render, error ? error->message : "window.__setFrame failed");
        return;
    }

    if (!render->failed)
        webkit_web_view_get_snapshot(render->view, WEBKIT_SNAPSHOT_REGION_VISIBLE,
            WEBKIT_SNAPSHOT_OPTIONS_TRANSPARENT_BACKGROUND, NULL, snapshot_finished, render);
}

static void next_frame(Render *render)
{
    static const char script[] =
        "await window.__setFrame(index);"
        "await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));"
        "return true;";
    GVariantDict dict;
    g_variant_dict_init(&dict, NULL);
    g_variant_dict_insert(&dict, "index", "u", render->start + render->completed);
    g_autoptr(GVariant) args = g_variant_ref_sink(g_variant_dict_end(&dict));

    render->timeout = g_timeout_add(TIMEOUT_MS, on_timeout, render);
    webkit_web_view_call_async_javascript_function(render->view, script, -1, args,
        NULL, NULL, NULL, frame_finished, render);
}

static gboolean poll_ready(gpointer data);

static void ready_finished(GObject *object, GAsyncResult *result, gpointer data)
{
    Render *render = data;
    g_autoptr(GError) error = NULL;
    g_autoptr(JSCValue) value = webkit_web_view_evaluate_javascript_finish(
        WEBKIT_WEB_VIEW(object), result, &error);
    if (render->failed)
        return;
    if (!value) {
        fail(render, error ? error->message : "could not read window.__ready");
        return;
    }
    if (jsc_value_to_boolean(value)) {
        render->ready = TRUE;
        stop_timeout(render);
        next_frame(render);
    } else {
        g_timeout_add(25, poll_ready, render);
    }
}

static gboolean poll_ready(gpointer data)
{
    Render *render = data;
    if (!render->failed)
        webkit_web_view_evaluate_javascript(render->view, "window.__ready === true", -1,
            NULL, NULL, NULL, ready_finished, render);
    return G_SOURCE_REMOVE;
}

static void load_changed(WebKitWebView *view, WebKitLoadEvent event, gpointer data)
{
    (void)view;
    Render *render = data;
    if (render->failed)
        return;
    if (event == WEBKIT_LOAD_STARTED && render->loaded) {
        fail(render, "the HTML navigated away during rendering");
    } else if (event == WEBKIT_LOAD_FINISHED && !render->loaded) {
        render->loaded = TRUE;
        poll_ready(render);
    }
}

static gboolean load_failed(WebKitWebView *view, WebKitLoadEvent event, const char *uri,
    GError *error, gpointer data)
{
    (void)view;
    (void)event;
    (void)uri;
    fail(data, error->message);
    return TRUE;
}

static void process_terminated(WebKitWebView *view, WebKitWebProcessTerminationReason reason, gpointer data)
{
    (void)view;
    g_autofree char *message = g_strdup_printf("the WebKit web process terminated (%d)", reason);
    fail(data, message);
}

int ada_render_webkit(const char *html, const char *outdir, uint32_t fps, uint32_t frames,
    int width, int height, uint32_t start)
{
    g_setenv("WEBKIT_DISABLE_DMABUF_RENDERER", "1", TRUE);
    g_setenv("GDK_SCALE", "1", TRUE);
    g_setenv("GDK_DPI_SCALE", "1", TRUE);
    if (!gtk_init_check(NULL, NULL)) {
        g_printerr("ada-render: GTK could not open a display for WebKitGTK\n");
        return 1;
    }

    g_autoptr(GError) error = NULL;
    g_autofree char *uri = g_filename_to_uri(html, NULL, &error);
    if (!uri) {
        g_printerr("ada-render: %s\n", error->message);
        return 1;
    }

    g_autoptr(WebKitWebContext) context = webkit_web_context_new_ephemeral();
    GtkWidget *window = gtk_offscreen_window_new();
    GtkWidget *widget = webkit_web_view_new_with_context(context);
    WebKitWebView *view = WEBKIT_WEB_VIEW(widget);
    webkit_settings_set_hardware_acceleration_policy(webkit_web_view_get_settings(view),
        WEBKIT_HARDWARE_ACCELERATION_POLICY_NEVER);
    webkit_web_view_set_is_muted(view, TRUE);

    // Make the output rate available before the composition's own scripts run.
    g_autofree char *script = g_strdup_printf("window.__fps = %u;", fps);
    WebKitUserScript *user_script = webkit_user_script_new(script, WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
        WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
    webkit_user_content_manager_add_script(webkit_web_view_get_user_content_manager(view), user_script);
    webkit_user_script_unref(user_script);

    gtk_window_set_default_size(GTK_WINDOW(window), width, height);
    gtk_container_add(GTK_CONTAINER(window), widget);
    gtk_widget_show_all(window);

    g_autoptr(GMainLoop) loop = g_main_loop_new(NULL, FALSE);
    Render render = { .loop = loop, .view = view, .outdir = outdir, .frames = frames, .start = start };
    g_signal_connect(view, "load-changed", G_CALLBACK(load_changed), &render);
    g_signal_connect(view, "load-failed", G_CALLBACK(load_failed), &render);
    g_signal_connect(view, "web-process-terminated", G_CALLBACK(process_terminated), &render);
    render.timeout = g_timeout_add(TIMEOUT_MS, on_timeout, &render);
    webkit_web_view_load_uri(view, uri);
    g_main_loop_run(loop);
    stop_timeout(&render);
    g_signal_handlers_disconnect_by_data(view, &render);
    gtk_widget_destroy(window);
    return render.failed ? 1 : 0;
}

typedef struct {
    GMainLoop *loop;
    WebKitWebView *view;
    WebKitPrintOperation *print_op;
    const char *output_uri;
    guint timeout;
    gboolean loaded;
    gboolean printing;
    gboolean done;
    gboolean failed;
} PdfRender;

static void pdf_fail(PdfRender *pdf, const char *message)
{
    if (!pdf->failed)
        g_printerr("ada-render: %s\n", message);
    pdf->failed = TRUE;
    g_main_loop_quit(pdf->loop);
}

static void pdf_stop_timeout(PdfRender *pdf)
{
    if (pdf->timeout != 0) {
        g_source_remove(pdf->timeout);
        pdf->timeout = 0;
    }
}

static gboolean pdf_on_timeout(gpointer data)
{
    PdfRender *pdf = data;
    pdf->timeout = 0;
    pdf_fail(pdf, pdf->printing ? "timed out printing HTML to PDF (15 s)"
                                : "timed out waiting for HTML to load for PDF export (15 s)");
    return G_SOURCE_REMOVE;
}

static gboolean is_blocked_network_uri(const char *uri)
{
    if (!uri)
        return FALSE;
    return g_ascii_strncasecmp(uri, "http://", 7) == 0
        || g_ascii_strncasecmp(uri, "https://", 8) == 0;
}

static gboolean pdf_decide_policy(WebKitWebView *view, WebKitPolicyDecision *decision,
    WebKitPolicyDecisionType type, gpointer data)
{
    (void)view;
    (void)data;
    if (type == WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION) {
        webkit_policy_decision_ignore(decision);
        return TRUE;
    }
    if (type == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION) {
        WebKitNavigationAction *action =
            webkit_navigation_policy_decision_get_navigation_action(
                WEBKIT_NAVIGATION_POLICY_DECISION(decision));
        WebKitURIRequest *request = action ? webkit_navigation_action_get_request(action) : NULL;
        const char *uri = request ? webkit_uri_request_get_uri(request) : NULL;
        if (is_blocked_network_uri(uri)) {
            webkit_policy_decision_ignore(decision);
            return TRUE;
        }
    }
    return FALSE;
}

static void pdf_resource_sent_request(WebKitWebResource *resource, WebKitURIRequest *request,
    WebKitURIResponse *redirected_response, gpointer data)
{
    (void)resource;
    (void)redirected_response;
    (void)data;
    const char *uri = request ? webkit_uri_request_get_uri(request) : NULL;
    if (is_blocked_network_uri(uri))
        webkit_uri_request_set_uri(request, "about:blank");
}

static void pdf_resource_load_started(WebKitWebView *view, WebKitWebResource *resource,
    WebKitURIRequest *request, gpointer data)
{
    (void)view;
    const char *uri = request ? webkit_uri_request_get_uri(request) : NULL;
    if (is_blocked_network_uri(uri))
        webkit_uri_request_set_uri(request, "about:blank");
    if (resource)
        g_signal_connect(resource, "sent-request", G_CALLBACK(pdf_resource_sent_request), data);
}

static void pdf_print_finished(WebKitPrintOperation *op, gpointer data)
{
    (void)op;
    PdfRender *pdf = data;
    pdf_stop_timeout(pdf);
    pdf->done = TRUE;
    g_main_loop_quit(pdf->loop);
}

static void pdf_print_failed(WebKitPrintOperation *op, GError *error, gpointer data)
{
    (void)op;
    PdfRender *pdf = data;
    pdf_fail(pdf, error ? error->message : "WebKit failed to print PDF");
}

static void pdf_start_print(PdfRender *pdf)
{
    if (pdf->failed || pdf->printing)
        return;
    pdf->printing = TRUE;

    WebKitPrintOperation *op = webkit_print_operation_new(pdf->view);
    GtkPrintSettings *settings = gtk_print_settings_new();
    gtk_print_settings_set_printer(settings, "Print to File");
    gtk_print_settings_set(settings, GTK_PRINT_SETTINGS_OUTPUT_FILE_FORMAT, "pdf");
    gtk_print_settings_set(settings, GTK_PRINT_SETTINGS_OUTPUT_URI, pdf->output_uri);
    webkit_print_operation_set_print_settings(op, settings);
    g_object_unref(settings);

    GtkPageSetup *setup = gtk_page_setup_new();
    GtkPaperSize *paper = gtk_paper_size_new(GTK_PAPER_NAME_A4);
    gtk_page_setup_set_paper_size(setup, paper);
    gtk_page_setup_set_top_margin(setup, 0.35, GTK_UNIT_INCH);
    gtk_page_setup_set_bottom_margin(setup, 0.35, GTK_UNIT_INCH);
    gtk_page_setup_set_left_margin(setup, 0.35, GTK_UNIT_INCH);
    gtk_page_setup_set_right_margin(setup, 0.35, GTK_UNIT_INCH);
    webkit_print_operation_set_page_setup(op, setup);
    gtk_paper_size_free(paper);
    g_object_unref(setup);

    pdf->print_op = op;
    g_signal_connect(op, "finished", G_CALLBACK(pdf_print_finished), pdf);
    g_signal_connect(op, "failed", G_CALLBACK(pdf_print_failed), pdf);
    webkit_print_operation_print(op);
}

static void pdf_load_changed(WebKitWebView *view, WebKitLoadEvent event, gpointer data)
{
    (void)view;
    PdfRender *pdf = data;
    if (pdf->failed)
        return;
    if (event == WEBKIT_LOAD_FINISHED && !pdf->loaded) {
        pdf->loaded = TRUE;
        pdf_start_print(pdf);
    }
}

static gboolean pdf_load_failed(WebKitWebView *view, WebKitLoadEvent event, const char *uri,
    GError *error, gpointer data)
{
    (void)view;
    (void)event;
    (void)uri;
    pdf_fail(data, error ? error->message : "failed to load HTML for PDF");
    return TRUE;
}

static void pdf_process_terminated(WebKitWebView *view, WebKitWebProcessTerminationReason reason,
    gpointer data)
{
    (void)view;
    g_autofree char *message = g_strdup_printf("the WebKit web process terminated (%d)", reason);
    pdf_fail(data, message);
}

int ada_render_pdf(const char *html, const char *output_pdf)
{
    g_setenv("WEBKIT_DISABLE_DMABUF_RENDERER", "1", TRUE);
    g_setenv("GDK_SCALE", "1", TRUE);
    g_setenv("GDK_DPI_SCALE", "1", TRUE);
    if (!gtk_init_check(NULL, NULL)) {
        g_printerr("ada-render: GTK could not open a display for WebKitGTK\n");
        return 1;
    }

    g_autoptr(GError) error = NULL;
    g_autofree char *input_uri = g_filename_to_uri(html, NULL, &error);
    if (!input_uri) {
        g_printerr("ada-render: %s\n", error ? error->message : "invalid input HTML path");
        return 1;
    }
    g_autofree char *output_uri = g_filename_to_uri(output_pdf, NULL, &error);
    if (!output_uri) {
        g_printerr("ada-render: %s\n", error ? error->message : "invalid output PDF path");
        return 1;
    }

    g_autoptr(WebKitWebContext) context = webkit_web_context_new_ephemeral();
    WebKitWebsiteDataManager *manager = webkit_web_context_get_website_data_manager(context);
    if (manager) {
        WebKitNetworkProxySettings *proxy = webkit_network_proxy_settings_new("http://127.0.0.1:0", NULL);
        webkit_website_data_manager_set_network_proxy_settings(
            manager, WEBKIT_NETWORK_PROXY_MODE_CUSTOM, proxy);
        webkit_network_proxy_settings_free(proxy);
    }

    GtkWidget *window = gtk_offscreen_window_new();
    GtkWidget *widget = webkit_web_view_new_with_context(context);
    WebKitWebView *view = WEBKIT_WEB_VIEW(widget);
    WebKitSettings *settings = webkit_web_view_get_settings(view);
    webkit_settings_set_hardware_acceleration_policy(settings, WEBKIT_HARDWARE_ACCELERATION_POLICY_NEVER);
    webkit_settings_set_enable_javascript(settings, FALSE);
    webkit_settings_set_enable_javascript_markup(settings, FALSE);
    webkit_settings_set_print_backgrounds(settings, TRUE);
    webkit_web_view_set_is_muted(view, TRUE);

    gtk_window_set_default_size(GTK_WINDOW(window), 900, 1200);
    gtk_container_add(GTK_CONTAINER(window), widget);
    gtk_widget_show_all(window);

    g_autoptr(GMainLoop) loop = g_main_loop_new(NULL, FALSE);
    PdfRender pdf = { .loop = loop, .view = view, .output_uri = output_uri };
    g_signal_connect(view, "decide-policy", G_CALLBACK(pdf_decide_policy), &pdf);
    g_signal_connect(view, "resource-load-started", G_CALLBACK(pdf_resource_load_started), &pdf);
    g_signal_connect(view, "load-changed", G_CALLBACK(pdf_load_changed), &pdf);
    g_signal_connect(view, "load-failed", G_CALLBACK(pdf_load_failed), &pdf);
    g_signal_connect(view, "web-process-terminated", G_CALLBACK(pdf_process_terminated), &pdf);
    pdf.timeout = g_timeout_add(TIMEOUT_MS, pdf_on_timeout, &pdf);
    webkit_web_view_load_uri(view, input_uri);
    g_main_loop_run(loop);
    pdf_stop_timeout(&pdf);
    if (pdf.print_op) {
        g_signal_handlers_disconnect_by_data(pdf.print_op, &pdf);
        g_object_unref(pdf.print_op);
        pdf.print_op = NULL;
    }
    g_signal_handlers_disconnect_by_data(view, &pdf);
    gtk_widget_destroy(window);
    return (pdf.failed || !pdf.done) ? 1 : 0;
}
