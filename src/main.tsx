/// <reference types="vite/client" />
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import "./index.css";

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || target.isContentEditable;
}

if (typeof window !== "undefined") {
  if (
    window.location.search.includes("window=island") ||
    window.location.hash.startsWith("#/island")
  ) {
    document.documentElement.classList.add("island-root");
  }

  window.addEventListener(
    "contextmenu",
    (e) => {
      if (isEditableElement(e.target)) {
        return;
      }
      e.preventDefault();
    },
    true,
  );

  window.addEventListener(
    "keydown",
    (e) => {
      const key = e.key.toLowerCase();
      const ctrlOrMeta = e.ctrlKey || e.metaKey;

      if (ctrlOrMeta && (key === "p" || key === "s" || key === "u")) {
        e.preventDefault();
        return;
      }
      if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
        e.preventDefault();
        return;
      }
      if (import.meta.env.PROD) {
        if (
          e.key === "F5" ||
          e.key === "F12" ||
          (ctrlOrMeta && key === "r") ||
          (ctrlOrMeta && e.shiftKey && key === "i")
        ) {
          e.preventDefault();
        }
      }
    },
    true,
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

if (typeof window !== "undefined") {
  const isSecondaryWindow =
    window.location.search.includes("window=island") ||
    window.location.hash.startsWith("#/island") ||
    window.location.hash.startsWith("#/overlay");

  if (!isSecondaryWindow) {
    requestAnimationFrame(() => {
      void invoke<{ startMinimized?: boolean }>("get_config")
        .then((cfg) => {
          if (!cfg?.startMinimized) {
            void getCurrentWindow().show();
          }
        })
        .catch(() => {
          void getCurrentWindow().show();
        });
    });
  }
}
