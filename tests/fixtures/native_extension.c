#include "../../native/extensions/v1.h"
#include <stdlib.h>
#include <string.h>

static void response(vectrune_extension_buffer_v1 *out, const char *json) {
    out->len = strlen(json);
    out->data = malloc(out->len);
    if (out->data != NULL) {
        memcpy(out->data, json, out->len);
    }
}

uint32_t vectrune_extension_abi_version(void) { return 1; }

int32_t vectrune_extension_create(const uint8_t *config, size_t config_len,
                                  void **instance, vectrune_extension_buffer_v1 *out) {
    (void)config;
    (void)config_len;
    *instance = malloc(1);
    response(out, "{}");
    return *instance == NULL || out->data == NULL ? 1 : 0;
}

int32_t vectrune_extension_invoke(void *instance, const uint8_t *request,
                                  size_t request_len, vectrune_extension_buffer_v1 *out) {
    (void)instance;
    (void)request;
    (void)request_len;
    response(out, "{\"from\":\"C\"}");
    return out->data == NULL ? 1 : 0;
}

void vectrune_extension_free(vectrune_extension_buffer_v1 buffer) {
    free(buffer.data);
}

void vectrune_extension_destroy(void *instance) { free(instance); }
