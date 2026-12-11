int kw_scene_verify(const char *path, const char *sha256hex);
int kw_chat_navigation_allowed(const char *url);
char *kw_extension_rpc(const char *absolute_private_workspace, const char *json_rpc);
void kw_extension_free(char *reply);
