// What the Pulse Deck reads of this Mac, natively: no subprocess, no privilege.
//
// AppleSMC packet layout and selectors adapted from Stats' SMC/smc.swift.
// Copyright (c) 2019 Serhiy Mytrovtsiy. MIT.
#import <Foundation/Foundation.h>
#import <AppKit/AppKit.h>
#include <IOKit/IOKitLib.h>
#include <IOKit/ps/IOPSKeys.h>
#include <IOKit/ps/IOPowerSources.h>
#include <IOKit/pwr_mgt/IOPMLib.h>
#include <ifaddrs.h>
#include <mach/mach.h>
#include <net/if.h>
#include <net/if_dl.h>
#include <string.h>
#include <sys/sysctl.h>
#include <time.h>

typedef struct {
    uint32_t type;
    uint32_t size;
    uint8_t bytes[32];
} BbnSMCValue;

typedef struct {
    uint32_t key;
    struct { uint8_t major, minor, build, reserved; uint16_t release; } version;
    struct { uint16_t version, length; uint32_t cpu, gpu, memory; } limits;
    struct { uint32_t size, type; uint8_t attributes; } info;
    uint8_t result, status, command;
    uint32_t index;
    uint8_t bytes[32];
} SMCPacket;

_Static_assert(sizeof(SMCPacket) == 80, "AppleSMC ABI changed");

static int32_t smc_call(uint32_t connection, SMCPacket *input, SMCPacket *output) {
    if (!connection) return kIOReturnNotOpen;
    size_t size = sizeof(*output);
    kern_return_t result = IOConnectCallStructMethod(connection, 2, input, sizeof(*input), output, &size);
    if (result != kIOReturnSuccess) return result;
    if (size != sizeof(*output) || output->result != 0) return kIOReturnError;
    return kIOReturnSuccess;
}

uint32_t bbn_smc_open(void) {
    io_service_t service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSMC"));
    if (!service) return 0;
    io_connect_t connection = 0;
    kern_return_t result = IOServiceOpen(service, mach_task_self(), 0, &connection);
    IOObjectRelease(service);
    return result == kIOReturnSuccess ? connection : 0;
}

void bbn_smc_close(uint32_t connection) {
    if (connection) IOServiceClose(connection);
}

int32_t bbn_smc_read(uint32_t connection, uint32_t key, BbnSMCValue *value) {
    SMCPacket input = {0}, output = {0};
    input.key = key;
    input.command = 9;
    int32_t result = smc_call(connection, &input, &output);
    if (result) return result;
    if (output.info.size == 0 || output.info.size > sizeof(value->bytes)) return kIOReturnBadArgument;
    value->type = output.info.type;
    value->size = output.info.size;
    input.info.size = output.info.size;
    input.command = 5;
    memset(&output, 0, sizeof(output));
    result = smc_call(connection, &input, &output);
    if (!result) memcpy(value->bytes, output.bytes, value->size);
    return result;
}

int32_t bbn_smc_write(uint32_t connection, uint32_t key, const BbnSMCValue *value) {
    if (value->size == 0 || value->size > 32) return kIOReturnBadArgument;
    SMCPacket input = {0}, output = {0};
    input.key = key;
    input.command = 6;
    input.info.size = value->size;
    memcpy(input.bytes, value->bytes, value->size);
    return smc_call(connection, &input, &output);
}

// User, system, idle and nice ticks since boot, in the kernel's own order.
int bbn_cpu_ticks(uint32_t out[4]) {
    host_cpu_load_info_data_t info;
    mach_msg_type_number_t count = HOST_CPU_LOAD_INFO_COUNT;
    mach_port_t host = mach_host_self();
    kern_return_t result = host_statistics(host, HOST_CPU_LOAD_INFO, (host_info_t)&info, &count);
    mach_port_deallocate(mach_task_self(), host);
    if (result != KERN_SUCCESS) return 0;
    for (int index = 0; index < 4; index++) out[index] = info.cpu_ticks[index];
    return 1;
}

int bbn_cpu_idle_state(void) { return CPU_STATE_IDLE; }

typedef struct {
    double total;
    double used;
    double swap_used;
    int32_t has_used;
    int32_t has_swap;
    // The kernel's level: 1 normal, 2 warning, 4 critical; 0 when it could not be read.
    int32_t pressure;
} BbnMemory;

void bbn_memory(BbnMemory *out) {
    memset(out, 0, sizeof(*out));
    out->total = (double)NSProcessInfo.processInfo.physicalMemory;
    vm_statistics64_data_t info;
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    mach_port_t host = mach_host_self();
    if (host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&info, &count) == KERN_SUCCESS) {
        double pages = (double)info.active_count + (double)info.inactive_count + (double)info.speculative_count + (double)info.wire_count
            + (double)info.compressor_page_count - (double)info.purgeable_count - (double)info.external_page_count;
        double used = pages * (double)vm_page_size;
        out->used = used < 0 ? 0 : used > out->total ? out->total : used;
        out->has_used = 1;
    }
    mach_port_deallocate(mach_task_self(), host);
    int32_t pressure = 0;
    size_t size = sizeof(pressure);
    if (sysctlbyname("kern.memorystatus_vm_pressure_level", &pressure, &size, NULL, 0) == 0) out->pressure = pressure > 0 ? pressure : 1;
    struct xsw_usage swap;
    size = sizeof(swap);
    if (sysctlbyname("vm.swapusage", &swap, &size, NULL, 0) == 0) {
        out->swap_used = (double)swap.xsu_used;
        out->has_swap = 1;
    }
}

typedef struct {
    char name[24];
    uint64_t received;
    uint64_t sent;
} BbnInterface;

// Physical links only, once each: utun, bridges and loopback would count VPN traffic twice.
int bbn_network(BbnInterface *out, int capacity) {
    struct ifaddrs *head = NULL;
    if (getifaddrs(&head) != 0 || !head) return 0;
    int count = 0;
    for (struct ifaddrs *entry = head; entry && count < capacity; entry = entry->ifa_next) {
        if (!entry->ifa_addr || entry->ifa_addr->sa_family != AF_LINK || !(entry->ifa_flags & IFF_UP) || !entry->ifa_data) continue;
        if (strncmp(entry->ifa_name, "en", 2) != 0 && strncmp(entry->ifa_name, "pdp_ip", 6) != 0) continue;
        const struct if_data *counters = (const struct if_data *)entry->ifa_data;
        strlcpy(out[count].name, entry->ifa_name, sizeof(out[count].name));
        out[count].received = counters->ifi_ibytes;
        out[count].sent = counters->ifi_obytes;
        count++;
    }
    freeifaddrs(head);
    return count;
}

// The busiest graphics device's utilisation, 0...100; 0 returned when none reports one.
int bbn_gpu_load(double *out) {
    io_iterator_t iterator = 0;
    if (IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOAccelerator"), &iterator) != KERN_SUCCESS) return 0;
    int found = 0;
    double maximum = 0;
    io_service_t service;
    while ((service = IOIteratorNext(iterator)) != 0) {
        NSDictionary *statistics = CFBridgingRelease(IORegistryEntryCreateCFProperty(service, CFSTR("PerformanceStatistics"), kCFAllocatorDefault, 0));
        IOObjectRelease(service);
        if (![statistics isKindOfClass:NSDictionary.class]) continue;
        id number = statistics[@"Device Utilization %"] ?: statistics[@"GPU Activity(%)"];
        if (![number isKindOfClass:NSNumber.class]) continue;
        double value = [number doubleValue];
        if (!isfinite(value) || value < 0 || value > 100) continue;
        if (!found || value > maximum) maximum = value;
        found = 1;
    }
    IOObjectRelease(iterator);
    *out = maximum;
    return found;
}

typedef struct {
    int32_t available;
    int32_t has_battery;
    int32_t percent;
    int32_t on_battery;
    int32_t charging;
} BbnPower;

void bbn_power(BbnPower *out) {
    memset(out, 0, sizeof(*out));
    CFTypeRef info = IOPSCopyPowerSourcesInfo();
    if (!info) return;
    NSArray *sources = CFBridgingRelease(IOPSCopyPowerSourcesList(info));
    if (!sources) { CFRelease(info); return; }
    out->available = 1;
    for (id source in sources) {
        NSDictionary *values = (__bridge NSDictionary *)IOPSGetPowerSourceDescription(info, (__bridge CFTypeRef)source);
        if (![values isKindOfClass:NSDictionary.class]) { out->available = 0; break; }
        if (![values[@kIOPSTypeKey] isEqual:@kIOPSInternalBatteryType]) continue;
        NSNumber *capacity = values[@kIOPSCurrentCapacityKey], *maximum = values[@kIOPSMaxCapacityKey];
        if (![capacity isKindOfClass:NSNumber.class] || ![maximum isKindOfClass:NSNumber.class] || maximum.integerValue <= 0) { out->available = 0; break; }
        long percent = capacity.integerValue * 100 / maximum.integerValue;
        out->has_battery = 1;
        out->percent = (int32_t)(percent < 0 ? 0 : percent > 100 ? 100 : percent);
        out->on_battery = [values[@kIOPSPowerSourceStateKey] isEqual:@kIOPSBatteryPowerValue];
        out->charging = [values[@kIOPSIsChargingKey] isKindOfClass:NSNumber.class] && [values[@kIOPSIsChargingKey] boolValue];
        break;
    }
    CFRelease(info);
}

// A volume's size, what Finder calls available (reclaimable space counted), and what is free
// right now. Returns a bit per value read: 1, 2, 4.
int bbn_disk(const char *path, double *total, double *important, double *available) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithPath:@(path)];
        NSDictionary *values = [url resourceValuesForKeys:@[NSURLVolumeTotalCapacityKey, NSURLVolumeAvailableCapacityForImportantUsageKey, NSURLVolumeAvailableCapacityKey] error:NULL];
        int read = 0;
        NSNumber *value;
        if ((value = values[NSURLVolumeTotalCapacityKey])) { *total = value.doubleValue; read |= 1; }
        if ((value = values[NSURLVolumeAvailableCapacityForImportantUsageKey])) { *important = value.doubleValue; read |= 2; }
        if ((value = values[NSURLVolumeAvailableCapacityKey])) { *available = value.doubleValue; read |= 4; }
        return read;
    }
}

// 0 nominal, 1 fair, 2 serious, 3 critical.
int bbn_thermal_state(void) { return (int)NSProcessInfo.processInfo.thermalState; }

// Seconds since boot, the time asleep not counted.
double bbn_uptime(void) { return (double)clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1e9; }

int bbn_active_processors(void) { return (int)NSProcessInfo.processInfo.activeProcessorCount; }

// System Settings → Accessibility → Display → Reduce motion.
int bbn_reduce_motion(void) { return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion ? 1 : 0; }

// Keep Awake: the native form of `caffeinate -i` (and `-d` with `display`). macOS owns the
// assertion's lifetime, so the process ending releases it even after a crash. Returns the
// assertion, or 0 with macOS's code in `code`.
uint32_t bbn_awake_create(int display, double timeout, int32_t *code) {
    IOPMAssertionID assertion = 0;
    NSMutableDictionary *properties = [NSMutableDictionary dictionary];
    properties[(__bridge NSString *)kIOPMAssertionTypeKey] = (__bridge NSString *)(display ? kIOPMAssertionTypePreventUserIdleDisplaySleep : kIOPMAssertionTypePreventUserIdleSystemSleep);
    properties[(__bridge NSString *)kIOPMAssertionLevelKey] = @(kIOPMAssertionLevelOn);
    properties[(__bridge NSString *)kIOPMAssertionNameKey] = @"Baboon — Keep Awake";
    if (timeout > 0) {
        properties[(__bridge NSString *)kIOPMAssertionTimeoutKey] = @(timeout < 1 ? 1 : timeout);
        properties[(__bridge NSString *)kIOPMAssertionTimeoutActionKey] = (__bridge NSString *)kIOPMAssertionTimeoutActionRelease;
    }
    IOReturn result = IOPMAssertionCreateWithProperties((__bridge CFDictionaryRef)properties, &assertion);
    *code = result;
    return result == kIOReturnSuccess ? assertion : 0;
}

void bbn_awake_release(uint32_t assertion) {
    if (assertion) IOPMAssertionRelease(assertion);
}
