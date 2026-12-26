# Hive Web

View the running Hive Web app next to Files and Changes in Paseo's right Explorer.
In a workspace, open the Command Center and choose **Open Hive Web**. Select the
address to open the same app in a browser. Use **Reload** after restarting Hive Web.

Paseo desktop and web load `http://127.0.0.1:4174` on the client device.
The app shows the same Hive workspace across Paseo projects. It keeps the
permissions of the running Hive Web instance. Use a read-only instance for viewing.

This optional client plugin has no server component. It never starts Hive,
proxies requests, or reads Hive records. A remote daemon does not forward
the client device's loopback address. Native mobile clients show a notice.
