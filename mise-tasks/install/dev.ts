#!/usr/bin/env node
//MISE description="Build this checkout and install or refresh hive-dev for other projects"
import { install } from "../../scripts/install-dev/install.ts";

try {
  await install();
} catch (error) {
  console.error("install:dev", error instanceof Error ? error.message : error);
  process.exitCode = 1;
}
