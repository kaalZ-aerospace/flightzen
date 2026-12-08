/* Synthetic edge cases for FlightZen's C header import: natural alignment,
 * little-endian bit-fields, typedef chains, nested structs, enums, strings,
 * unions and large arrays. */
#pragma once
#include <stdint.h>

#define NCELLS (2 * 2)
#define LABEL_LEN 8

typedef uint16_t raw_t;
typedef raw_t cell_t;

typedef enum { MODE_A = 1, MODE_B = 2 } kz_mode_t;

struct vec3 {
    float x, y, z;
};

/** @flightzen packet apid=0x42 primary_header secondary_header=custom id=kind:7 */
typedef struct {
    uint8_t     hdr[6];             /* CCSDS primary header (dropped) */
    uint32_t    seconds;            // aligned to 4: two octets of padding before
    uint8_t     kind;
    uint8_t     flags_a : 3;
    uint8_t     flags_b : 4;
    int16_t     temp;               /**< [degC] */
    cell_t      cells[NCELLS];
    struct vec3 rate;
    kz_mode_t   mode;
    char        label[LABEL_LEN];
    union { uint32_t u; float f; } raw;
    double      t;
    uint8_t     big[100];
    uint8_t     last;
} MiniHk_t;

/* Not annotated: becomes a packet only with --packet. */
struct plain {
    uint8_t a;
    uint32_t b;
};
