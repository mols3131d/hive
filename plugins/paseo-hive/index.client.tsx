import type {
  PluginClientContext,
  PluginWorkspacePanelProps,
} from "@getpaseo/plugin/client";
import { useState } from "react";
import { Pressable, Text, View } from "react-native";
import { HiveFrame, hiveUrl, openInBrowser } from "./client/web";

function HivePanel({ theme, layout }: PluginWorkspacePanelProps) {
  const [reload, setReload] = useState(0);
  const { foreground, foregroundMuted, surface0 } = theme.colors;
  const fontSize = theme.fontSize?.sm ?? 13;
  const padding = layout.compact ? 6 : 8;
  if (layout.platform !== "web") {
    return (
      <View style={{ padding }}>
        <Text style={{ color: foreground, fontSize }}>
          Open this panel in Paseo desktop or web on the machine running Hive
          Web.
        </Text>
      </View>
    );
  }
  return (
    <View style={{ flex: 1, backgroundColor: surface0 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
        }}
      >
        <Pressable
          accessibilityRole="link"
          accessibilityLabel="Open Hive Web in a browser"
          onPress={openInBrowser}
          style={{ padding }}
        >
          <Text style={{ color: foregroundMuted, fontSize }}>{hiveUrl} ↗</Text>
        </Pressable>
        <Pressable
          accessibilityRole="button"
          onPress={() => setReload((n) => n + 1)}
          style={{ padding }}
        >
          <Text style={{ color: foreground, fontSize }}>Reload</Text>
        </Pressable>
      </View>
      <HiveFrame key={reload} />
    </View>
  );
}

export default function contribute(client: PluginClientContext) {
  const removePanel = client.addWorkspacePanel({
    id: "hive-web",
    title: "Hive Web",
    icon: "Hexagon",
    locations: ["explorer"],
    Component: HivePanel,
  });
  const removeCommand = client.addCommandCenterItem({
    id: "open-hive-web",
    title: "Open Hive Web",
    icon: "Hexagon",
    context: "workspace",
    onSelect({ workspaceLayout }) {
      workspaceLayout.open(
        { panelId: "hive-web" },
        { placement: { type: "explorer" } },
      );
      workspaceLayout.explorer.show();
    },
  });
  return () => {
    removeCommand();
    removePanel();
  };
}
