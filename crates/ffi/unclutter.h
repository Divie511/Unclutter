#ifndef UNCLUTTER_FFI_H
#define UNCLUTTER_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifdef _WIN32
#define UNCLUTTER_CALL __cdecl
#else
#define UNCLUTTER_CALL
#endif

typedef struct {
    uint8_t *data;
    size_t len;
} UnclutterBuffer;

uint32_t UNCLUTTER_CALL unclutter_abi_version(void);

/* Input is at most 1 MiB of UTF-8 JSON, borrowed for this call only.
 * Run blocking commands on a worker and serialize commands per database.
 * The reply is UTF-8 JSON and is not NUL-terminated. Copy it before freeing it.
 */
UnclutterBuffer UNCLUTTER_CALL unclutter_execute(const uint8_t *data, size_t len);

/* Release exactly once using the DLL that returned the unmodified buffer. */
void UNCLUTTER_CALL unclutter_buffer_free(UnclutterBuffer buffer);

#ifdef __cplusplus
}
#endif

#endif
