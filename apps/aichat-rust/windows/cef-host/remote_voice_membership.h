#pragma once

#include <cstdint>
#include <functional>
#include <string>
#include <utility>

#include "include/cef_parser.h"
#include "include/cef_task.h"
#include "include/cef_urlrequest.h"

namespace keepwork_cef {
inline constexpr char kVoiceLoginRequest[] = "Keepwork.VoiceLoginRequest";
inline constexpr char kVoiceLoginReply[] = "Keepwork.VoiceLoginReply";
inline constexpr char kReadVoiceLogin[] = R"JS((() => {
  if (window !== window.top || location.origin !== "https://keepwork.com" ||
      location.pathname !== "/chat") return null;
  const sdk = window.keepwork;
  if (!sdk || typeof sdk.token !== "string" || sdk.token.length > 8192) return null;
  const realm = new URL(sdk.baseURL, location.href).href.replace(/\/$/, "");
  if (realm !== "https://api.keepwork.com/core/v0" && realm !== "https://keepwork.com/core/v0") return null;
  return sdk.token;
})())JS";

enum class VoiceAccess { Checking, Granted, SignInRequired, SvipRequired, Unavailable };

class VoiceProfileRequest final : public CefURLRequestClient {
 public:
  CefRefPtr<CefURLRequest> Start(const std::string& token) {
    auto request = CefRequest::Create();
    request->SetURL("https://api.keepwork.com/core/v0/users/profile");
    request->SetMethod("GET");
    request->SetHeaderByName("Authorization", "Bearer " + token, true);
    request->SetHeaderByName("Cache-Control", "no-cache", true);
    request->SetFlags(UR_FLAG_SKIP_CACHE | UR_FLAG_STOP_ON_REDIRECT);
    return CefURLRequest::Create(request, this, nullptr);
  }

  bool done() const { return done_; }
  VoiceAccess access() const { return access_; }

  void OnRequestComplete(CefRefPtr<CefURLRequest> request) override {
    done_ = true;
    const auto response = request->GetResponse();
    if (request->GetRequestStatus() == UR_SUCCESS && response) {
      if (response->GetStatus() == 401) access_ = VoiceAccess::SignInRequired;
      if (response->GetStatus() == 403) access_ = VoiceAccess::SvipRequired;
      if (response->GetStatus() == 200) {
        const auto result = CefParseJSON(body_, JSON_PARSER_RFC);
        const CefRefPtr<CefDictionaryValue> profile = result && result->GetType() == VTYPE_DICTIONARY
          ? result->GetDictionary() : CefRefPtr<CefDictionaryValue>();
        if (profile && profile->HasKey("vip")) {
          const auto type = profile->GetType("vip");
          // Keepwork computes vip against the subscription deadline when it serves the profile.
          const bool active = (type == VTYPE_BOOL && profile->GetBool("vip")) ||
            (type == VTYPE_INT && profile->GetInt("vip") == 1);
          access_ = active ? VoiceAccess::Granted : VoiceAccess::SvipRequired;
        }
      }
    }
    body_.clear();
  }

  void OnDownloadData(CefRefPtr<CefURLRequest> request, const void* data, size_t length) override {
    if (length > 256 * 1024 - body_.size()) {
      request->Cancel();
      return;
    }
    body_.append(static_cast<const char*>(data), length);
  }

  void OnUploadProgress(CefRefPtr<CefURLRequest>, int64_t, int64_t) override {}
  void OnDownloadProgress(CefRefPtr<CefURLRequest>, int64_t, int64_t) override {}
  bool GetAuthCredentials(bool, const CefString&, int, const CefString&, const CefString&,
                          CefRefPtr<CefAuthCallback>) override { return false; }

 private:
  std::string body_;
  bool done_ = false;
  VoiceAccess access_ = VoiceAccess::Unavailable;
  IMPLEMENT_REFCOUNTING(VoiceProfileRequest);
};

class VoiceMembershipTick final : public CefTask {
 public:
  explicit VoiceMembershipTick(std::function<void()> tick) : tick_(std::move(tick)) {}
  void Execute() override { tick_(); }

 private:
  std::function<void()> tick_;
  IMPLEMENT_REFCOUNTING(VoiceMembershipTick);
};
}  // namespace keepwork_cef
