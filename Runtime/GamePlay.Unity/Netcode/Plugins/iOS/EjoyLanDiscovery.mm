#import <Foundation/Foundation.h>
#include <arpa/inet.h>

@interface EjoyLanDiscovery : NSObject<NSNetServiceBrowserDelegate,NSNetServiceDelegate>
@property(nonatomic,strong) NSNetService *host;
@property(nonatomic,strong) NSNetServiceBrowser *browser;
@property(nonatomic,strong) NSMutableDictionary<NSString*,NSNetService*> *services;
@property(nonatomic,strong) NSMutableDictionary<NSString*,NSString*> *rooms;
@property(nonatomic) BOOL failed;
@end
@implementation EjoyLanDiscovery
- (void)netServiceBrowser:(NSNetServiceBrowser*)b didFindService:(NSNetService*)s moreComing:(BOOL)more {
    if (b!=self.browser || self.services[s.name] || self.services.count>=48) return;
    self.services[s.name]=s;
    s.delegate=self;
    [s resolveWithTimeout:6];
}
- (void)netServiceBrowser:(NSNetServiceBrowser*)b didRemoveService:(NSNetService*)s moreComing:(BOOL)more {
    if (b!=self.browser) return;
    self.services[s.name].delegate = nil;
    [self.services[s.name] stop];
    [self.services removeObjectForKey:s.name];
    [self.rooms removeObjectForKey:s.name];
}
- (void)netServiceDidResolveAddress:(NSNetService*)s {
    if(self.services[s.name]!=s) return;
    for(NSData *data in s.addresses) {
        if(data.length<sizeof(sockaddr_in)) continue;
        const sockaddr_in *a=(const sockaddr_in*)data.bytes;
        char ip[INET_ADDRSTRLEN];
        if(a->sin_family==AF_INET && inet_ntop(AF_INET,&a->sin_addr,ip,sizeof(ip))) {
            NSString *name = [[s.name componentsSeparatedByCharactersInSet:
                [NSCharacterSet controlCharacterSet]] componentsJoinedByString:@" "];
            self.rooms[s.name]=[NSString stringWithFormat:@"%@\t%s:%ld",name,ip,(long)s.port];
            break;
        }
    }
}
- (void)netServiceBrowser:(NSNetServiceBrowser*)b didNotSearch:(NSDictionary*)error {
    self.failed=YES; NSLog(@"Ejoy browse failed %@",error);
}
- (void)netService:(NSNetService*)s didNotPublish:(NSDictionary*)error {
    self.failed=YES; NSLog(@"Ejoy publish failed %@",error);
}
- (void)netService:(NSNetService*)s didNotResolve:(NSDictionary*)error {
    if (self.services[s.name] == s) [self.services removeObjectForKey:s.name];
}
@end

extern "C" void EjoyLanStop(void *handle) {
    EjoyLanDiscovery *lan = (__bridge_transfer EjoyLanDiscovery *)handle;
    lan.browser.delegate = nil;
    [lan.browser stop];
    lan.host.delegate = nil;
    [lan.host stop];
    for (NSNetService *s in lan.services.allValues) { s.delegate = nil; [s stop]; }
}

extern "C" void *EjoyLanStart(const char *serviceType, const char *name, int port) {
    NSString *type = [NSString stringWithUTF8String:serviceType];
    EjoyLanDiscovery *lan = [EjoyLanDiscovery new];
    if (port > 0) {
        lan.host = [[NSNetService alloc] initWithDomain:@"local." type:type
            name:[NSString stringWithUTF8String:name] port:port];
        lan.host.delegate = lan;
        [lan.host publish];
    } else {
        lan.services = [NSMutableDictionary dictionary];
        lan.rooms = [NSMutableDictionary dictionary];
        lan.browser = [NSNetServiceBrowser new];
        lan.browser.delegate = lan;
        [lan.browser searchForServicesOfType:type inDomain:@"local."];
    }
    return (__bridge_retained void *)lan;
}

extern "C" char *EjoyLanSnapshot(void *handle) {
    EjoyLanDiscovery *lan = (__bridge EjoyLanDiscovery *)handle;
    if (lan.failed) return strdup("!");
    NSString *list = [[lan.rooms.allValues sortedArrayUsingSelector:@selector(compare:)]
        componentsJoinedByString:@"\n"];
    return strdup(list.UTF8String ?: "");
}
