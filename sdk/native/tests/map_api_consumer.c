#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "libolayer_native.h"

static const uint8_t request[] =
    "{\"version\":1,\"operation\":{\"kind\":\"wms\",\"endpoint\":{\"base\":\"https://example.test\",\"path\":\"/ows?tenant=one#map\"},\"layers\":\"roads\",\"styles\":\"\",\"bounds\":{\"epsg\":4326,\"min_x\":10,\"min_y\":20,\"max_x\":30,\"max_y\":40},\"width\":256,\"height\":128,\"format\":\"image/png\",\"transparency\":\"transparent\"}}";

typedef int (*MapWireOperation)(const uint8_t *, uintptr_t, uint8_t *, uintptr_t,
                                uintptr_t *, int *);

/* Keep callback linkage in this consumer's language; each wrapper calls the
   generated extern-C declaration without converting a C-linkage function ptr
   to a C++-linkage function-pointer type. */
static int build_request_adapter(const uint8_t *input, uintptr_t input_len,
                                 uint8_t *output, uintptr_t output_capacity,
                                 uintptr_t *required_length, int *error_code) {
    return olayer_map_build_request_json(input, input_len, output, output_capacity,
                                         required_length, error_code);
}

static int parse_capabilities_adapter(const uint8_t *input, uintptr_t input_len,
                                      uint8_t *output, uintptr_t output_capacity,
                                      uintptr_t *required_length, int *error_code) {
    return olayer_map_parse_capabilities_json(input, input_len, output,
                                               output_capacity, required_length,
                                               error_code);
}

static int validate_model_adapter(const uint8_t *input, uintptr_t input_len,
                                  uint8_t *output, uintptr_t output_capacity,
                                  uintptr_t *required_length, int *error_code) {
    return olayer_map_validate_model_json(input, input_len, output, output_capacity,
                                          required_length, error_code);
}

static int check_json_operation(MapWireOperation operation, const uint8_t *input,
                                uintptr_t input_len, const char *expected_a,
                                const char *expected_b) {
    uintptr_t required = 0;
    int error_code = -1;
    if (operation(input, input_len, NULL, 0, &required, &error_code) != 1 ||
        required == 0 || required > 4096 || error_code != 0) return 1;

    const uintptr_t capacity = required;
    uint8_t *output = (uint8_t *)malloc(capacity + 1);
    if (output == NULL) return 2;
    memset(output, 0xa5, capacity + 1);
    if (operation(input, input_len, output, capacity - 1, &required, &error_code) != 1 ||
        required != capacity || error_code != 0) { free(output); return 3; }
    for (uintptr_t i = 0; i <= capacity; i++) {
        if (output[i] != 0xa5) { free(output); return 4; }
    }
    if (operation(input, input_len, output, capacity, &required, &error_code) != 0 ||
        required != capacity || error_code != 0) { free(output); return 5; }
    output[capacity] = 0;
    const int valid = strstr((const char *)output, expected_a) != NULL &&
                      strstr((const char *)output, expected_b) != NULL;
    free(output);
    return valid ? 0 : 6;
}

int main(void) {
    if (check_json_operation(build_request_adapter, request,
                             sizeof(request) - 1, "BBOX=20%2C10%2C40%2C30", "#map") != 0) return 1;

    uintptr_t required = 0;
    int error_code = -1;

    const uint8_t bad_version[] = "{\"version\":2,\"operation\":{}}";
    const int error_status = olayer_map_build_request_json(
        bad_version, sizeof(bad_version) - 1, NULL, 0, &required, &error_code);
    if (error_status != -2 || error_code != 12) return 6;

    const uint8_t xml[] = "<WMS_Capabilities version=\"1.3.0\"><Service><Title>Demo</Title></Service><Capability><Layer><Name>roads</Name></Layer></Capability></WMS_Capabilities>";
    if (check_json_operation(parse_capabilities_adapter, xml, sizeof(xml) - 1,
                             "\"service\":\"WMS\"", "\"layers\":[\"roads\"]") != 0) return 7;

    const uint8_t coverage[] = "{\"version\":1,\"operation\":{\"kind\":\"coverage_scalar\",\"bounds\":{\"epsg\":4326,\"min_x\":0,\"min_y\":0,\"max_x\":1,\"max_y\":1},\"width\":1,\"height\":1,\"sample_type\":\"Float64\",\"samples\":[4]}}";
    if (check_json_operation(validate_model_adapter, coverage,
                             sizeof(coverage) - 1, "\"version\":1", "\"valid\":true") != 0) return 8;
    const int model_error = olayer_map_validate_model_json(
        bad_version, sizeof(bad_version) - 1, NULL, 0, &required, &error_code);
    if (model_error != -2 || error_code != 12) return 9;

    puts("Map Core C consumer passed");
    return 0;
}
