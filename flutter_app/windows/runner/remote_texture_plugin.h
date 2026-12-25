#ifndef RUNNER_REMOTE_TEXTURE_PLUGIN_H_
#define RUNNER_REMOTE_TEXTURE_PLUGIN_H_

#include <flutter/flutter_engine.h>

void RegisterRemoteTexturePlugin(flutter::FlutterEngine* engine, HWND top_level_hwnd);
void UnregisterRemoteTexturePlugin();

#endif  // RUNNER_REMOTE_TEXTURE_PLUGIN_H_
