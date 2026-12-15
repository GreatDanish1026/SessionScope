import { useRef, useCallback, useEffect, useState } from "react";

import Sidebar from "./components/Sidebar";
import WhatsNew from "./components/WhatsNew";
import GamePage from "./pages/GamePage";
import SessionPage from "./pages/SessionPage";
import Sessions from "./pages/Sessions";
import Setup from "./pages/Setup";
import Games from "./pages/Games";
import Home from "./pages/Home";
import Settings from "./pages/Settings";
import PcChecks from "./pages/PcChecks";
import {
  dismissWhatsNew,
  getAppStatus,
  getWhatsNew,
  getLibraryFolders,
  getLiveSessions,
  getScanInfo,
  getOverlaySettings,
  getSettings,
  listGames,
  onEvent,
  recentSessions,
  takePendingOpen,
} from "./services/app";
import { useUpdates } from "./services/updates";

export default function App() {
  const [page, setPage] = useState("home");
  const [gameId, setGameId] = useState(null);
  const [sessionId, setSessionId] = useState(null);
  const [sessionBack, setSessionBack] = useState("sessions");
  const updates = useUpdates();
  const [whatsNew, setWhatsNew] = useState(null);
  const mainRef = useRef(null);
  useEffect(() => {
    mainRef.current?.scrollTo(0, 0);
  }, [page, gameId, sessionId]);
  const openGame = (id) => {
    setGameId(id);
    setPage("game");
  };
  const openSession = (id) => {
    setSessionBack(page === "session" ? sessionBack : page);
    setSessionId(id);
    setPage("session");
  };
  const BACK_LABELS = { home: "Home", game: "Game", sessions: "Sessions", games: "Games" };
  const [status, setStatus] = useState(null);
  const [live, setLive] = useState([]);
  const [games, setGames] = useState([]);
  const [sessions, setSessions] = useState([]);
  const [folders, setFolders] = useState([]);
  const [scanInfo, setScanInfo] = useState(null);
  const [settings, setSettings] = useState(null);
  const [overlay, setOverlay] = useState(null);

  const refreshLibrary = useCallback(() => {
    listGames().then(setGames, console.error);
    getLibraryFolders().then(setFolders, console.error);
    getScanInfo().then(setScanInfo, console.error);
  }, []);

  const refreshSessions = useCallback(() => {
    recentSessions(12).then(setSessions, console.error);
    listGames().then(setGames, console.error);
  }, []);

  useEffect(() => {
    getAppStatus().then(setStatus, console.error);
    getLiveSessions().then(setLive, console.error);
    const refreshSettings = () => getSettings().then(setSettings, console.error);
    refreshSettings();
    const refreshOverlay = () => getOverlaySettings().then(setOverlay, console.error);
    refreshOverlay();
    refreshLibrary();
    refreshSessions();
    const offs = [
      onEvent("live-changed", setLive),
      onEvent("library-changed", refreshLibrary),
      onEvent("art-changed", refreshLibrary),
      onEvent("sessions-changed", refreshSessions),
      onEvent("settings-changed", refreshSettings),
      onEvent("paused-changed", refreshSettings),
      onEvent("overlay-settings-changed", refreshOverlay),
    ];
    return () => offs.forEach((off) => off());
  }, [refreshLibrary, refreshSessions]);

  // A clicked session-end notification opens that session.
  useEffect(() => {
    const open = (id) => {
      setSessionBack("sessions");
      setSessionId(id);
      setPage("session");
      takePendingOpen();
    };
    takePendingOpen().then((id) => id != null && open(id), console.error);
    return onEvent("open-session", open);
  }, []);

  // Once after an update: this version's notes.
  const setupDone = !!settings?.setupDone;
  useEffect(() => {
    if (setupDone) getWhatsNew().then(setWhatsNew, console.error);
  }, [setupDone]);

  if (settings && !settings.setupDone) {
    return (
      <Setup
        settings={settings}
        games={games}
        overlay={overlay}
        onSettings={setSettings}
        onOverlay={setOverlay}
        onDone={(next) => {
          setSettings(next);
          setPage("home");
        }}
      />
    );
  }

  return (
    <div className="app-backdrop flex h-full">
      <Sidebar active={page === "game" ? "games" : page === "session" ? "sessions" : page} onSelect={setPage} liveCount={live.filter((s) => s.confirmed).length}
        paused={settings?.paused}
        update={updates.update}
      />
      {whatsNew && (
        <WhatsNew
          whatsNew={whatsNew}
          onClose={() => {
            setWhatsNew(null);
            dismissWhatsNew().catch(console.error);
          }}
        />
      )}
      <main ref={mainRef} className="min-w-0 flex-1 overflow-y-auto px-10 py-8">
        {page === "home" && <Home live={live} games={games} sessions={sessions} status={status} settings={settings} overlay={overlay} onOpenSession={openSession} onOpenSettings={() => setPage("settings")} />}
        {page === "games" && (
          <Games games={games} folders={folders} scanInfo={scanInfo} onChanged={refreshLibrary} onOpen={openGame} live={live} />
        )}
        {page === "game" && gameId != null && (
          <GamePage key={gameId} gameId={gameId} live={live} onBack={() => setPage("games")} onOpenSession={openSession} />
        )}
        {page === "sessions" && <Sessions games={games} onOpen={openSession} />}
        {page === "checks" && <PcChecks />}
        {page === "session" && sessionId != null && (
          <SessionPage
            key={sessionId}
            sessionId={sessionId}
            backLabel={BACK_LABELS[sessionBack] ?? "Back"}
            onBack={() => setPage(sessionBack)}
            onOpenGame={openGame}
          />
        )}
        {page === "settings" && (
          <Settings
            settings={settings}
            status={status}
            onChanged={setSettings}
            overlay={overlay}
            onOverlayChanged={setOverlay}
            updates={updates}
            liveCount={live.filter((s) => s.confirmed).length}
          />
        )}
      </main>
    </div>
  );
}
