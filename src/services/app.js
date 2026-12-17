import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** App, database and PresentMon status from the Rust core. */
export const getAppStatus = () => invoke("get_app_status");

export const getLiveSessions = () => invoke("get_live_sessions");
export const getScanInfo = () => invoke("get_scan_info");
export const rescanLibrary = () => invoke("rescan_library");

export const listGames = () => invoke("list_games");
export const recentSessions = (limit = 20) => invoke("recent_sessions", { limit });
export const setGameIgnored = (gameId, ignored) => invoke("set_game_ignored", { gameId, ignored });

export const getLibraryFolders = () => invoke("get_library_folders");
export const setLibraryFolders = (folders) => invoke("set_library_folders", { folders });

export const getSettings = () => invoke("get_settings");
export const setTrayOptions = (closeToTray, minimizeToTray) =>
  invoke("set_tray_options", { closeToTray, minimizeToTray });
export const setAutostart = (enabled, minimized) => invoke("set_autostart", { enabled, minimized });
export const setPaused = (paused) => invoke("set_paused", { paused });
export const joinPerfLogUsers = () => invoke("join_perf_log_users");

export const getSessionDetail = (sessionId) => invoke("get_session_detail", { sessionId });
export const listSessions = (gameId, limit) => invoke("list_sessions", { gameId, limit });
export const setSessionNotes = (sessionId, notes, tags) => invoke("set_session_notes", { sessionId, notes, tags });
export const allSessionTags = () => invoke("all_session_tags");
export const getGameDetail = (gameId) => invoke("get_game_detail", { gameId });
export const getCompareOptions = (gameId) => invoke("get_compare_options", { gameId });
export const getWhatsNew = () => invoke("get_whats_new");
export const getReleaseNotes = () => invoke("get_release_notes");
export const dismissWhatsNew = () => invoke("dismiss_whats_new");
export const compareGroups = (gameId, a, b) => invoke("compare_groups", { gameId, a, b });
export const setFetchArt = (enabled) => invoke("set_fetch_art", { enabled });
export const finishSetup = () => invoke("finish_setup");
export const deleteSession = (sessionId) => invoke("delete_session", { sessionId });
export const deleteGameHistory = (gameId) => invoke("delete_game_history", { gameId });
export const getDataInfo = () => invoke("get_data_info");
export const exportSession = (sessionId, path) => invoke("export_session", { sessionId, path });
export const exportSessions = (path) => invoke("export_sessions", { path });
export const setNotifySessionEnd = (enabled) => invoke("set_notify_session_end", { enabled });
export const testNotification = () => invoke("test_notification");
export const getCpuTempStatus = () => invoke("get_cpu_temp_status");
export const getGpuSources = () => invoke("get_gpu_sources");
export const guessGameName = (path) => invoke("guess_game_name", { path });
export const addGame = (path, name) => invoke("add_game", { path, name });
export const renameGame = (gameId, name) => invoke("rename_game", { gameId, name });
export const getTrackPrompt = () => invoke("get_track_prompt");
export const answerTrackPrompt = (track, name) => invoke("answer_track_prompt", { track, name });
export const setupCpuTemp = () => invoke("setup_cpu_temp");
export const removeCpuTemp = () => invoke("remove_cpu_temp");
export const takePendingOpen = () => invoke("take_pending_open");
export const openTarget = (target) => invoke("open_target", { target });
export const setRetention = (keepSessionsDays, keepTimelinesDays) =>
  invoke("set_retention", { keepSessionsDays, keepTimelinesDays });

export const getOverlaySettings = () => invoke("get_overlay_settings");
export const setOverlaySettings = (settings) => invoke("set_overlay_settings", { settings });
export const configureOverlayHotkey = () => invoke("configure_overlay_hotkey");
export const getInGameOverlay = (gameId) => invoke("get_in_game_overlay", { gameId });
export const setInGameOverlay = (gameId, on) => invoke("set_in_game_overlay", { gameId, on });

export const getPcChecks = () => invoke("get_pc_checks");
export const runPcCheckAction = (action) => invoke("run_pc_check_action", { action });
export const getGameDriverSettings = (gameId) => invoke("get_game_driver_settings", { gameId });
export const setGameDriverSetting = (gameId, setting, choice, number = null) =>
  invoke("set_game_driver_setting", { gameId, setting, choice, number });
export const getExperiments = (gameId) => invoke("get_experiments", { gameId });
export const startExperiment = (gameId, name, trial) => invoke("start_experiment", { gameId, name, trial });
export const finishExperiment = (id, keep) => invoke("finish_experiment", { id, keep });
export const deleteExperiment = (id) => invoke("delete_experiment", { id });

/** Subscribe to a backend event; returns an unsubscribe function for useEffect. */
export function onEvent(name, handler) {
  const pending = listen(name, (event) => handler(event.payload));
  return () => {
    pending.then((unlisten) => unlisten());
  };
}
