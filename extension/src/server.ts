import { execFile } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { promisify } from "node:util";
import * as vscode from "vscode";
import { LanguageClient, type LanguageClientOptions, type ServerOptions, State } from "vscode-languageclient/node";

import { StatusChangedNotification } from "./protocol";
import { provideRenameEdits } from "./renameFocus";
import { serverArgs, serverPath, settings } from "./settings";
import { log, runningClient, state } from "./state";
import { refreshStatus, showStopped } from "./statusBar";

/** What belongs to the current client: disposed with it. */
let clientDisposables: vscode.Disposable[] = [];

/** The last start, stop or restart: they run one after the other. */
let queue: Promise<void> = Promise.resolve();

function enqueue(action: () => Promise<void>): Promise<void> {
  queue = queue.then(action).catch((error) => {
    log(`Papyrus language server: ${String(error)}`);
  });
  return queue;
}

/** Starts the language server and connects the client to it. */
export function startServer(context: vscode.ExtensionContext): Promise<void> {
  return enqueue(() => launch(context));
}

async function launch(context: vscode.ExtensionContext): Promise<void> {
  const command = serverPath(context);
  if (!fs.existsSync(command)) {
    void vscode.window.showErrorMessage(
      `Papyrus language server not found: ${command}. Build it with \`cargo build --release\` or set \`papyrus.server.path\`.`,
    );
    showStopped();
    return;
  }

  const args = serverArgs();
  const serverOptions: ServerOptions = {
    run: { command, args },
    debug: { command, args, options: { env: { ...process.env, RUST_LOG: "debug" } } },
  };
  const watcher = vscode.workspace.createFileSystemWatcher("**/{*.psc,*.flg,papyrus.toml,papyrus.local.toml}");
  const clientOptions: LanguageClientOptions = {
    documentSelector: [
      { scheme: "file", language: "papyrus" },
      { scheme: "file", language: "papyrus-flags" },
      { scheme: "file", pattern: "**/papyrus.toml" },
      { scheme: "file", pattern: "**/papyrus.local.toml" },
    ],
    // Read at each start: the client starts a crashed server again by itself.
    initializationOptions: () => settings(),
    outputChannel: state.output,
    synchronize: {
      fileEvents: watcher,
    },
    // A rename of a script renames its file: keep the focus in the editor.
    middleware: { provideRenameEdits },
  };

  const client = new LanguageClient("papyrus", "Papyrus Analyzer", serverOptions, clientOptions);
  state.client = client;
  clientDisposables.push(
    watcher,
    client.onDidChangeState((e) => {
      if (e.newState === State.Running) {
        void refreshStatus();
      } else if (e.newState === State.Stopped) {
        showStopped();
      }
    }),
    // The server reloaded papyrus.toml (created, saved, deleted): the mode,
    // the sources and the explorer follow.
    client.onNotification(StatusChangedNotification, () => void refreshStatus()),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("papyrus") && client.isRunning()) {
        void client.sendNotification("workspace/didChangeConfiguration", { settings: settings() });
        setTimeout(() => void refreshStatus(), 500);
      }
    }),
  );

  try {
    await client.start();
  } catch (error) {
    log(`Failed to start the Papyrus language server: ${String(error)}`);
    void vscode.window.showErrorMessage("Failed to start the Papyrus language server. See the output for details.");
  }
}

/**
 * Stops the server and forgets its client, in any state: running, crashed, not
 * started, or hanging (the client kills a process that does not exit).
 */
async function disposeClient(): Promise<void> {
  const client = state.client;
  state.client = undefined;
  const disposables = clientDisposables;
  clientDisposables = [];
  try {
    if (client?.state === State.Starting) {
      // A client cannot be stopped while it starts.
      await client.start().catch(() => undefined);
    }
    await client?.dispose();
  } catch (error) {
    // Crashed, or killed for not answering: stopped all the same.
    log(`The Papyrus language server did not stop normally: ${String(error)}`);
  }
  for (const disposable of disposables) {
    disposable.dispose();
  }
}

/** `papyrus.stopServer`, also when the extension is deactivated. */
export function stopServer(): Promise<void> {
  return enqueue(async () => {
    await disposeClient();
    showStopped(true);
  });
}

/**
 * `papyrus.restartServer`: a new process, whatever happened to the old one
 * (crashed, hanging, stopped by the user).
 */
export function restartServer(): Promise<void> {
  return enqueue(async () => {
    const context = state.context;
    if (!context) {
      return;
    }
    await disposeClient();
    await launch(context);
    if (runningClient()) {
      void vscode.window.setStatusBarMessage("Papyrus language server restarted", 3000);
    }
  });
}

/**
 * `papyrus.clearCache`: deletes the cache of the server and starts it again,
 * which reads every script anew.
 */
export function clearCache(): Promise<void> {
  return enqueue(async () => {
    const context = state.context;
    if (!context) {
      return;
    }
    // Stopped first: it could be writing the cache.
    await disposeClient();
    try {
      const { stdout } = await promisify(execFile)(serverPath(context), ["cache", "clean"]);
      log(stdout.trim());
      void vscode.window.showInformationMessage(`Papyrus: ${stdout.trim()}`);
    } catch (error) {
      log(`Cannot clear the cache: ${String(error)}`);
      void vscode.window.showErrorMessage("Failed to clear the Papyrus cache. See the output for details.");
    }
    await launch(context);
  });
}
