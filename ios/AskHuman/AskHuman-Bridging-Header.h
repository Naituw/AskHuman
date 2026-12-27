#import <Network/Network.h>
#import <WebKit/WebKit.h>

// Use the Objective-C property to avoid a runtime dependency on the Swift WebKit overlay.
static inline void AHSetPreviewProxy(WKWebsiteDataStore *store, NSString *port, NSString *password) {
    nw_endpoint_t endpoint = nw_endpoint_create_host("127.0.0.1", port.UTF8String);
    nw_proxy_config_t proxy = nw_proxy_config_create_http_connect(endpoint, NULL);
    nw_proxy_config_set_failover_allowed(proxy, false);
    nw_proxy_config_add_match_domain(proxy, "mac.localhost");
    nw_proxy_config_set_username_and_password(proxy, "AskHuman", password.UTF8String);
    store.proxyConfigurations = @[proxy];
}
