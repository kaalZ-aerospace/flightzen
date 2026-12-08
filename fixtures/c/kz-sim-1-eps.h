/*
 * KZ-SIM-1 EPS telemetry and one telecommand as flight software C structs.
 * Synthetic: written for FlightZen's tests to match fixtures/kz-sim-1.flightzen.
 * Big-endian target; each struct is the application data after the PUS-C
 * secondary header.
 */
#ifndef KZ_SIM_1_EPS_H
#define KZ_SIM_1_EPS_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define KZ_EPS_APID     0x064
#define KZ_TC_APID      (0x0C8)
#define KZ_SA_PANELS    (5 + 3)   /* body panels plus deployables */

typedef enum __attribute__((packed)) {
    IDLE = 0,
    CHARGING,
    DISCHARGING,
    FAULT
} EpsChargeState_t;

typedef enum __attribute__((packed)) {
    SAFE = 0,
    NOMINAL = 1,
    PAYLOAD = 2,
    CRITICAL = 3,
    SURVIVAL = 4
} EpsMode_t;

typedef enum __attribute__((packed)) { OFF = 0, ON = 1 } OnOff_t;

/* One solar array string. */
typedef struct {
    uint16_t voltage; /**< [mV] string voltage */
    uint16_t current; /**< [mA] string current */
} SaString_t;

#pragma pack(push, 1)

/**
 * Electrical power system housekeeping.
 * @flightzen packet apid=0x064 service=3 subservice=25 secondary_header=pus_tm_v2 name=EPS_HK
 */
typedef struct {
    uint16_t         batt_voltage;          /**< [mV] battery voltage */
    int16_t          batt_current;          /**< [mA] battery current, + charging */
    uint16_t         batt_temp;             ///< raw thermistor count
    uint8_t          batt_soc;              /**< [%] state of charge */
    EpsChargeState_t batt_charge_state : 2;
    EpsMode_t        eps_mode          : 3;
    OnOff_t          batt_heater_on    : 1;
    OnOff_t          batt_balancing    : 1;
    uint8_t                            : 1; /* spare */
    SaString_t       sa[KZ_SA_PANELS];      /* +X, -X, +Y, -Y, +Z, dep1..dep3 */
    uint16_t         bus_3v3_voltage;       /**< [mV] */
    uint16_t         bus_3v3_current;       /**< [mA] */
    uint16_t         bus_5v_voltage;        /**< [mV] */
    uint16_t         bus_5v_current;        /**< [mA] */
    uint16_t         bus_12v_voltage;       /**< [mV] */
    uint16_t         bus_12v_current;       /**< [mA] */
    OnOff_t          sw_obc     : 1;
    OnOff_t          sw_adcs    : 1;
    OnOff_t          sw_ttc     : 1;
    OnOff_t          sw_payload : 1;
    OnOff_t          sw_xband   : 1;
    OnOff_t          sw_gnss    : 1;
    OnOff_t          sw_rw      : 1;
    OnOff_t          sw_heaters : 1;
    OnOff_t          sw_mtq     : 1;
    OnOff_t          sw_st      : 1;
    OnOff_t          sw_spare1  : 1;
    OnOff_t          sw_spare2  : 1;
    uint16_t         mppt_temp;
    uint16_t         eps_board_temp;
    uint16_t         eps_reboot_count;
    uint8_t          latchup_count;
    uint16_t         total_power_in;        /**< [cW] */
    uint16_t         total_power_out;       /**< [cW] */
} KzEpsHk_t;

#pragma pack(pop)

typedef enum : uint8_t {
    CH_OBC, CH_ADCS, CH_TTC, CH_PAYLOAD, CH_XBAND, CH_GNSS,
    CH_RW, CH_HEATERS, CH_MTQ, CH_ST, CH_SPARE1, CH_SPARE2
} EpsChannel_t;

/**
 * Switch a power channel on.
 * @flightzen command apid=0x0C8 service=130 subservice=1 secondary_header=pus_tc_v2 name=EPS_SWITCH_ON
 */
struct __attribute__((packed)) kz_eps_switch_on {
    EpsChannel_t channel; /**< Power channel */
};

int kz_eps_send_hk(const KzEpsHk_t *hk);

#ifdef __cplusplus
}
#endif

#endif /* KZ_SIM_1_EPS_H */
