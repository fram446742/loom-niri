/*
 * Logs ext-idle-notify-v1 idled/resumed transitions for a seat.
 * Used to diagnose "locks/suspends despite activity": run it, then type or move
 * the real pointer. A RESUMED line (or no IDLED at all) means the compositor
 * reset the idle timer; IDLED while interacting means it did not.
 */
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include "client.h"

static struct ext_idle_notifier_v1 *notifier;
static struct wl_seat *seat;
static double t0;

static double now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static void on_idled(void *data, struct ext_idle_notification_v1 *n) {
    (void)data; (void)n;
    printf("IDLED +%.2f\n", now() - t0);
    fflush(stdout);
}

static void on_resumed(void *data, struct ext_idle_notification_v1 *n) {
    (void)data; (void)n;
    printf("RESUMED +%.2f\n", now() - t0);
    fflush(stdout);
}

static const struct ext_idle_notification_v1_listener notification_listener = {
    .idled = on_idled,
    .resumed = on_resumed,
};

static void on_global(void *data, struct wl_registry *registry, uint32_t name,
                      const char *interface, uint32_t version) {
    (void)data; (void)version;
    if (!strcmp(interface, "ext_idle_notifier_v1"))
        notifier = wl_registry_bind(registry, name, &ext_idle_notifier_v1_interface, 1);
    else if (!strcmp(interface, "wl_seat") && !seat)
        // The first wl_seat is the user's main seat; the second one is the agent seat.
        seat = wl_registry_bind(registry, name, &wl_seat_interface, 1);
}

static void on_global_remove(void *data, struct wl_registry *registry, uint32_t name) {
    (void)data; (void)registry; (void)name;
}

static const struct wl_registry_listener registry_listener = {on_global, on_global_remove};

static int dispatch_until(struct wl_display *display, double deadline) {
    while (now() < deadline) {
        double left = deadline - now();
        struct pollfd pfd = {.fd = wl_display_get_fd(display), .events = POLLIN};
        int rc = poll(&pfd, 1, (int)(left * 1000));
        if (rc < 0) return 1;
        if (rc == 0) break;
        if (wl_display_dispatch(display) < 0) return 1;
        wl_display_flush(display);
    }
    return 0;
}

int main(int argc, char **argv) {
    int timeout_ms = argc > 1 ? atoi(argv[1]) : 3000;
    double duration = argc > 2 ? atof(argv[2]) : 10.0;
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) { perror("wl_display_connect"); return 1; }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    wl_display_roundtrip(display);
    if (!notifier || !seat) {
        fprintf(stderr, "missing ext_idle_notifier_v1 or wl_seat\n");
        return 2;
    }
    struct ext_idle_notification_v1 *notification =
        ext_idle_notifier_v1_get_idle_notification(notifier, timeout_ms, seat);
    ext_idle_notification_v1_add_listener(notification, &notification_listener, NULL);
    wl_display_flush(display);
    t0 = now();
    int rc = dispatch_until(display, t0 + duration);
    printf("DONE +%.2f\n", now() - t0);
    ext_idle_notification_v1_destroy(notification);
    wl_display_disconnect(display);
    return rc;
}
