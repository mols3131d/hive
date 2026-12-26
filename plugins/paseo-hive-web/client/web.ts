import { createElement } from "react";
import { Platform } from "react-native";

export const hiveUrl = "http://127.0.0.1:4174";

declare const window: {
  open(url: string, target: string, features: string): unknown;
};

export function openInBrowser() {
  if (Platform.OS === "web")
    window.open(hiveUrl, "_blank", "noopener,noreferrer");
}

// Hive Web owns navigation and its same-origin session inside the frame.
export function HiveFrame() {
  if (Platform.OS !== "web") return null;
  return createElement("iframe", {
    title: "Hive Web",
    src: hiveUrl,
    referrerPolicy: "no-referrer",
    sandbox: "allow-scripts allow-same-origin",
    style: { width: "100%", flex: 1, minHeight: 0, border: 0 },
  });
}
