# Paseo plugin for Hive Web

Start [Hive Web](../../docs/DEVELOPMENT.md#hive-web) independently on its default
port. Verify that [the local app](http://127.0.0.1:4174) opens on the device
running the Paseo client. For a synthetic demo, run this from the Hive root
with the repository dependencies installed.

```sh
npm run dev -w hive-web -- --port 4174 --strictPort
```

Use Paseo 0.22.4 or later with plugins enabled. Only install trusted code.
From the Hive root on the daemon machine, run the following for a local checkout.

```sh
cd plugins/paseo-hive-web
npm ci --ignore-scripts
npm run typecheck
paseo plugin install "$PWD"
paseo plugin ls paseo-hive-web
```

Approve the client prompt in Paseo, then follow [Open Hive Web](OVERVIEW.md).
After edits, typecheck and run `paseo plugin reload paseo-hive-web`.

## Smoke test

Open the command twice. Verify a single Explorer tab, navigate to Areas, and
check that the tab remains usable at narrow widths. Stop the demo, reload
the panel, then restart the demo and reload again. The app should return.
If the panel stays blank, verify the displayed address in a browser and
check whether the client allows local frames. The plugin never changes
network bindings, session checks or browser policy.
