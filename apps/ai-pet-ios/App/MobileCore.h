#include <stdint.h>

int kw_scene_verify(const char *path, const char *sha256hex);
int kw_chat_navigation_allowed(const char *url);
char *kw_extension_rpc(const char *absolute_private_workspace, const char *json_rpc);
void kw_extension_free(char *reply);

uint64_t kw_realtime_create(const char *config_json);
char *kw_realtime_feed_server_json(uint64_t handle, const char *server_json);
char *kw_realtime_feed_local_event(uint64_t handle, const char *event_json);
int kw_realtime_should_send_uplink(uint64_t handle);
void kw_realtime_destroy(uint64_t handle);
char *kw_tunnel_derive_keys(const char *pairing_token, const char *device_id);
