import { invoke } from "@tauri-apps/api/core";

/** App, database and PresentMon status from the Rust core. */
export function getAppStatus() {
  return invoke("get_app_status");
}
