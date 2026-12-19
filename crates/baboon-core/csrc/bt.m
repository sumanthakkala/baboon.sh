// The Battery Service (0x180F) of each connected LE device that has one: connect (the system's
// link is already up; this is the app's use of it), find Battery Level (0x2A19), read it, and
// listen for its notifications. Every call and every delegate call is on the main queue.
//
// macOS asks the user the first time a central is made, and ends a process whose bundle has no
// NSBluetoothAlwaysUsageDescription; so the central is made only on `bbn_bt_start`, which the app
// calls when access is already allowed or the user asked for it.

#import <CoreBluetooth/CoreBluetooth.h>
#import <Foundation/Foundation.h>

typedef void (*bbn_bt_state_fn)(int state);
typedef void (*bbn_bt_change_fn)(void);

@interface BBNBatteryCentral : NSObject <CBCentralManagerDelegate, CBPeripheralDelegate>
@property(nonatomic, strong) CBCentralManager *manager;
@property(nonatomic, strong) NSMutableDictionary<NSUUID *, CBPeripheral *> *peripherals;
@property(nonatomic, strong) NSMutableDictionary<NSUUID *, NSArray *> *values;
@property(nonatomic) BOOL active;
@property(nonatomic) bbn_bt_state_fn onState;
@property(nonatomic) bbn_bt_change_fn onChange;
@end

static CBUUID *service_uuid(void) { return [CBUUID UUIDWithString:@"180F"]; }
static CBUUID *level_uuid(void) { return [CBUUID UUIDWithString:@"2A19"]; }

@implementation BBNBatteryCentral

- (instancetype)init {
    if ((self = [super init])) {
        _peripherals = [NSMutableDictionary dictionary];
        _values = [NSMutableDictionary dictionary];
        _manager = [[CBCentralManager alloc] initWithDelegate:self queue:dispatch_get_main_queue()];
    }
    return self;
}

- (void)changed {
    if (self.onChange) self.onChange();
}

- (void)resume {
    self.active = YES;
    [self rescan];
}

- (void)pause {
    self.active = NO;
    for (CBPeripheral *peripheral in self.peripherals.allValues) [self.manager cancelPeripheralConnection:peripheral];
    [self.peripherals removeAllObjects];
}

- (CBCharacteristic *)levelOf:(CBPeripheral *)peripheral {
    for (CBService *service in peripheral.services ?: @[]) {
        if (![service.UUID isEqual:service_uuid()]) continue;
        for (CBCharacteristic *characteristic in service.characteristics ?: @[]) {
            if ([characteristic.UUID isEqual:level_uuid()]) return characteristic;
        }
    }
    return nil;
}

// Picks up devices connected since, lets go of ones gone, and reads each again.
- (void)rescan {
    if (!self.active || self.manager.state != CBManagerStatePoweredOn) return;
    NSArray<CBPeripheral *> *connected = [self.manager retrieveConnectedPeripheralsWithServices:@[ service_uuid() ]];
    NSMutableSet<NSUUID *> *ids = [NSMutableSet set];
    for (CBPeripheral *peripheral in connected) [ids addObject:peripheral.identifier];
    for (NSUUID *id in self.peripherals.allKeys) {
        if (![ids containsObject:id]) {
            [self.manager cancelPeripheralConnection:self.peripherals[id]];
            [self.peripherals removeObjectForKey:id];
        }
    }
    BOOL gone = NO;
    for (NSUUID *id in self.values.allKeys) {
        if (![ids containsObject:id]) {
            [self.values removeObjectForKey:id];
            gone = YES;
        }
    }
    for (CBPeripheral *peripheral in connected) {
        if (!self.peripherals[peripheral.identifier]) {
            self.peripherals[peripheral.identifier] = peripheral;
            peripheral.delegate = self;
            [self.manager connectPeripheral:peripheral options:nil];
        } else if (peripheral.state == CBPeripheralStateConnected) {
            CBCharacteristic *level = [self levelOf:peripheral];
            if (level) [peripheral readValueForCharacteristic:level];
        } else if (peripheral.state == CBPeripheralStateDisconnected) {
            [self.manager connectPeripheral:peripheral options:nil];
        }
    }
    if (gone) [self changed];
}

- (void)centralManagerDidUpdateState:(CBCentralManager *)central {
    if (central.state != CBManagerStatePoweredOn) {
        [self.peripherals removeAllObjects];
        [self.values removeAllObjects];
    }
    if (self.onState) self.onState((int)central.state);
    [self rescan];
}

- (void)centralManager:(CBCentralManager *)central didConnectPeripheral:(CBPeripheral *)peripheral {
    for (CBService *service in peripheral.services ?: @[]) {
        if ([service.UUID isEqual:service_uuid()]) {
            [peripheral discoverCharacteristics:@[ level_uuid() ] forService:service];
            return;
        }
    }
    [peripheral discoverServices:@[ service_uuid() ]];
}

- (void)centralManager:(CBCentralManager *)central didDisconnectPeripheral:(CBPeripheral *)peripheral error:(NSError *)error {
    // Our own letting go on a pause keeps the reading; the device going away does not.
    if (!self.active) return;
    [self.peripherals removeObjectForKey:peripheral.identifier];
    if (self.values[peripheral.identifier]) {
        [self.values removeObjectForKey:peripheral.identifier];
        [self changed];
    }
}

- (void)centralManager:(CBCentralManager *)central didFailToConnectPeripheral:(CBPeripheral *)peripheral error:(NSError *)error {
    [self.peripherals removeObjectForKey:peripheral.identifier];
}

- (void)peripheral:(CBPeripheral *)peripheral didDiscoverServices:(NSError *)error {
    for (CBService *service in peripheral.services ?: @[]) {
        if ([service.UUID isEqual:service_uuid()]) [peripheral discoverCharacteristics:@[ level_uuid() ] forService:service];
    }
}

- (void)peripheral:(CBPeripheral *)peripheral didDiscoverCharacteristicsForService:(CBService *)service error:(NSError *)error {
    for (CBCharacteristic *characteristic in service.characteristics ?: @[]) {
        if (![characteristic.UUID isEqual:level_uuid()]) continue;
        [peripheral readValueForCharacteristic:characteristic];
        if (characteristic.properties & CBCharacteristicPropertyNotify) [peripheral setNotifyValue:YES forCharacteristic:characteristic];
    }
}

- (void)peripheral:(CBPeripheral *)peripheral didUpdateValueForCharacteristic:(CBCharacteristic *)characteristic error:(NSError *)error {
    if (error || ![characteristic.UUID isEqual:level_uuid()] || characteristic.value.length < 1) return;
    uint8_t byte = ((const uint8_t *)characteristic.value.bytes)[0];
    if (byte > 100 || !self.active) return;
    NSArray *reading = @[ peripheral.name ?: @"Bluetooth device", @(byte) ];
    if ([self.values[peripheral.identifier] isEqualToArray:reading]) return;
    self.values[peripheral.identifier] = reading;
    [self changed];
}

// One line per device, ordered by identifier: the percent, a tab, the name.
- (NSString *)readings {
    NSArray<NSUUID *> *ids = [self.values.allKeys sortedArrayUsingComparator:^NSComparisonResult(NSUUID *a, NSUUID *b) {
      return [a.UUIDString compare:b.UUIDString];
    }];
    NSMutableString *out = [NSMutableString string];
    for (NSUUID *id in ids) {
        NSArray *reading = self.values[id];
        NSString *name = [[reading[0] stringByReplacingOccurrencesOfString:@"\n" withString:@" "] stringByReplacingOccurrencesOfString:@"\t"
                                                                                                                             withString:@" "];
        [out appendFormat:@"%@\t%@\n", reading[1], name];
    }
    return out;
}

@end

static BBNBatteryCentral *the_central;

// 0 not determined, 1 restricted, 2 denied, 3 allowed always.
int bbn_bt_authorization(void) {
    if (@available(macOS 10.15, *)) return (int)CBManager.authorization;
    return 3;
}

// Whether this process's bundle says why it uses Bluetooth: without it macOS ends the process.
int bbn_bt_usage_described(void) {
    return [NSBundle.mainBundle objectForInfoDictionaryKey:@"NSBluetoothAlwaysUsageDescription"] != nil;
}

// Makes the central once; macOS asks the user then if it has not. Main thread.
void bbn_bt_start(bbn_bt_state_fn on_state, bbn_bt_change_fn on_change) {
    if (the_central) return;
    the_central = [[BBNBatteryCentral alloc] init];
    the_central.onState = on_state;
    the_central.onChange = on_change;
}

void bbn_bt_resume(void) { [the_central resume]; }
void bbn_bt_pause(void) { [the_central pause]; }
void bbn_bt_rescan(void) { [the_central rescan]; }

// The readings as `readings` writes them, into a malloc'd string the caller frees.
char *bbn_bt_readings(void) {
    NSString *text = the_central ? [the_central readings] : @"";
    return strdup(text.UTF8String ?: "");
}
