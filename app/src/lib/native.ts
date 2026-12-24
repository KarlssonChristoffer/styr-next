import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";

export interface Server {
  port: number;
  token: string;
}

/** Where the server is and the key to it. In a plain browser, used while developing, they come after `#` in the address. */
export async function server(): Promise<Server> {
  if (isTauri()) return invoke<Server>("server");
  const given = new URLSearchParams(location.hash.slice(1));
  if (given.has("token")) {
    sessionStorage.server = JSON.stringify({ port: Number(given.get("port")), token: given.get("token") });
    history.replaceState(null, "", location.pathname);
  }
  if (!sessionStorage.server) throw new Error("Open Styr in its own window.");
  return JSON.parse(sessionStorage.server);
}

export async function openUrl(url: string) {
  if (!/^https?:\/\//i.test(url)) return;
  if (isTauri()) await invoke("open_url", { url });
  else window.open(url, "_blank", "noopener");
}

export async function pickFolder(): Promise<string | null> {
  return isTauri() ? open({ directory: true, title: "Choose folder" }) : null;
}
export const canPickFolder = isTauri();

/** Tells the user something happened, only when they look elsewhere. */
export async function notify(title: string, body: string) {
  if (!isTauri() || document.hasFocus()) return;
  await getCurrentWindow().requestUserAttention(2);
  if ((await isPermissionGranted()) || (await requestPermission()) === "granted") sendNotification({ title, body });
}

/** Shows a folder in the computer's own file manager. */
export const openFolder = (path: string) => invoke<void>("open_folder", { path });
