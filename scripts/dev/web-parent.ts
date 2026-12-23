// Loaded only in the connected Web child. Close the listener even if its
// supervisor is killed. Allow an unsuccessful launch to exit on its own.
process.once("disconnect", () => process.exit(1));
process.channel?.unref();
