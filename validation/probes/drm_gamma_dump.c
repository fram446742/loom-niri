/*
 * Read-only HDR/gamma state dump for the live AMD session.
 *
 * Reports the connected connector's Colorspace/max bpc/HDR_OUTPUT_METADATA and
 * every CRTC's GAMMA_LUT blob plus the maximum R/G/B entry. The HDR acceptance
 * check is: while the connector signals BT2020_RGB with metadata, no CRTC may
 * carry a non-zero SDR gamma LUT (entries are u16 R,G,B,reserved).
 *
 * Build: gcc -O2 -o drm_gamma_dump drm_gamma_dump.c $(pkg-config --cflags --libs libdrm)
 * Run:   ./drm_gamma_dump /dev/dri/card1
 */
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

static const char *enum_name(drmModePropertyRes *prop, uint64_t value) {
    for (int i = 0; i < prop->count_enums; i++)
        if (prop->enums[i].value == value) return prop->enums[i].name;
    return NULL;
}

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/dri/card1";
    int fd = open(path, O_RDWR | O_CLOEXEC);
    if (fd < 0) { perror(path); return 1; }
    /* The colorop/legacy-property split requires atomic first. */
    drmSetClientCap(fd, DRM_CLIENT_CAP_ATOMIC, 1);
    drmSetClientCap(fd, DRM_CLIENT_CAP_PLANE_COLOR_PIPELINE, 1);

    drmModeRes *res = drmModeGetResources(fd);
    if (!res) { perror("resources"); return 1; }

    printf("{");
    int first = 1;
    for (int i = 0; i < res->count_connectors; i++) {
        drmModeConnector *c = drmModeGetConnector(fd, res->connectors[i]);
        if (!c || c->connection != DRM_MODE_CONNECTED) { if (c) drmModeFreeConnector(c); continue; }
        drmModeObjectProperties *p = drmModeObjectGetProperties(fd, c->connector_id, DRM_MODE_OBJECT_CONNECTOR);
        if (!p) { drmModeFreeConnector(c); continue; }
        char colorspace[64] = "none";
        uint64_t max_bpc = 0, hdr = 0;
        for (unsigned j = 0; j < p->count_props; j++) {
            drmModePropertyRes *pr = drmModeGetProperty(fd, p->props[j]);
            if (!pr) continue;
            if (!strcmp(pr->name, "Colorspace")) {
                const char *name = enum_name(pr, p->prop_values[j]);
                snprintf(colorspace, sizeof colorspace, "%s", name ? name : "unknown");
            } else if (!strcmp(pr->name, "max bpc")) {
                max_bpc = p->prop_values[j];
            } else if (!strcmp(pr->name, "HDR_OUTPUT_METADATA")) {
                hdr = p->prop_values[j];
            }
            drmModeFreeProperty(pr);
        }
        printf("%s\"connector\":{\"id\":%u,\"colorspace\":\"%s\",\"max_bpc\":%llu,\"hdr_metadata\":%s}",
               first ? "" : ",", c->connector_id, colorspace,
               (unsigned long long)max_bpc, hdr ? "true" : "false");
        first = 0;
        drmModeFreeObjectProperties(p);
        drmModeFreeConnector(c);
    }

    printf("%s\"crtcs\":[", first ? "" : ",");
    int first_crtc = 1;
    for (int i = 0; i < res->count_crtcs; i++) {
        unsigned id = res->crtcs[i];
        drmModeObjectProperties *p = drmModeObjectGetProperties(fd, id, DRM_MODE_OBJECT_CRTC);
        if (!p) continue;
        uint64_t blob = 0;
        for (unsigned j = 0; j < p->count_props; j++) {
            drmModePropertyRes *pr = drmModeGetProperty(fd, p->props[j]);
            if (!pr) continue;
            if (!strcmp(pr->name, "GAMMA_LUT")) blob = p->prop_values[j];
            drmModeFreeProperty(pr);
        }
        uint16_t r = 0, g = 0, b = 0;
        unsigned entries = 0;
        if (blob) {
            drmModePropertyBlobRes *b_blob = drmModeGetPropertyBlob(fd, blob);
            if (b_blob && b_blob->length >= 8) {
                const uint16_t *v = b_blob->data;
                entries = b_blob->length / 8; /* drm_color_lut = 4 x u16 */
                for (unsigned k = 0; k < entries; k++) {
                    if (v[k * 4 + 0] > r) r = v[k * 4 + 0];
                    if (v[k * 4 + 1] > g) g = v[k * 4 + 1];
                    if (v[k * 4 + 2] > b) b = v[k * 4 + 2];
                }
            }
            if (b_blob) drmModeFreePropertyBlob(b_blob);
        }
        printf("%s{\"id\":%u,\"gamma_blob\":%llu,\"entries\":%u,\"max_r\":%u,\"max_g\":%u,\"max_b\":%u}",
               first_crtc ? "" : ",", id, (unsigned long long)blob, entries, r, g, b);
        first_crtc = 0;
        drmModeFreeObjectProperties(p);
    }
    printf("]}\n");
    drmModeFreeResources(res);
    close(fd);
    return 0;
}
