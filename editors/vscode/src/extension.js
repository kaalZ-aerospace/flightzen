// FlightZen VS Code extension: lint diagnostics, canonical formatting and
// the generated data book, all on the `flightzen` binary — no language
// server, the CLI is the single source of truth.

const vscode = require('vscode');
const cp = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

let collection;
let warnedMissing = false;

function bin() {
  return vscode.workspace.getConfiguration('flightzen').get('path', 'flightzen');
}

function denyWarnings() {
  return vscode.workspace
    .getConfiguration('flightzen')
    .get('lint.denyWarnings', false);
}

function isFlightzen(doc) {
  return doc && doc.languageId === 'flightzen' && doc.uri.scheme === 'file';
}

// Run `flightzen` with `args`. The CLI exits 1 on findings and 2 on
// usage/input errors — both are answers, not failures; only a missing
// binary or spawn failure counts as an error here.
function run(args, cb) {
  cp.execFile(
    bin(),
    args,
    { maxBuffer: 8 * 1024 * 1024 },
    (err, stdout, stderr) => {
      if (err && (err.code === 'ENOENT' || err.errno === 'ENOENT')) {
        if (!warnedMissing) {
          warnedMissing = true;
          vscode.window.showWarningMessage(
            `flightzen: '${bin()}' not found — set the flightzen.path ` +
              'setting or install the CLI.'
          );
        }
        return;
      }
      cb({
        code: typeof err?.code === 'number' ? err.code : 0,
        stdout,
        stderr,
      });
    }
  );
}

// `lint --format json` findings (and the PARSE finding) carry a 1-based
// "line"; fall back to the document head when a path does not resolve.
function rangeFor(doc, line) {
  const i = Math.max(0, Math.min((line ?? 1) - 1, doc.lineCount - 1));
  return doc.lineAt(i).range;
}

function lintDocument(doc) {
  if (!isFlightzen(doc)) {
    return;
  }
  const args = ['lint', doc.uri.fsPath, '--format', 'json'];
  if (denyWarnings()) {
    args.push('--deny-warnings');
  }
  run(args, (res) => {
    if (!res) {
      return;
    }
    const diags = [];
    for (const line of res.stdout.split('\n')) {
      const t = line.trim();
      if (!t.startsWith('{')) {
        continue;
      }
      let x;
      try {
        x = JSON.parse(t);
      } catch {
        continue;
      }
      const d = new vscode.Diagnostic(
        rangeFor(doc, x.line),
        x.path ? `${x.message} (${x.path})` : String(x.message),
        x.severity === 'error'
          ? vscode.DiagnosticSeverity.Error
          : vscode.DiagnosticSeverity.Warning
      );
      d.source = 'flightzen';
      d.code = x.code;
      diags.push(d);
    }
    // A file that fails to parse emits the PARSE finding on stdout already;
    // stderr only matters when nothing parseable came back at all.
    if (diags.length === 0 && res.code === 2 && res.stderr.trim()) {
      const d = new vscode.Diagnostic(
        rangeFor(doc, 1),
        res.stderr.trim(),
        vscode.DiagnosticSeverity.Error
      );
      d.source = 'flightzen';
      collection.set(doc.uri, [d]);
      return;
    }
    collection.set(doc.uri, diags);
  });
}

function lintAll() {
  for (const doc of vscode.workspace.textDocuments) {
    lintDocument(doc);
  }
}

// `fmt` canonicalises a file; unsaved buffers go through a temp file so
// formatting reflects what the user sees, not what is on disk.
function formatDocument(doc) {
  return new Promise((resolve) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'flightzen-fmt-'));
    const tmp = path.join(dir, 'doc.flightzen');
    fs.writeFileSync(tmp, doc.getText());
    run(['fmt', tmp], (res) => {
      fs.rmSync(dir, { recursive: true, force: true });
      if (!res || res.code !== 0 || res.stdout === doc.getText()) {
        return resolve([]);
      }
      resolve([
        vscode.TextEdit.replace(
          new vscode.Range(
            doc.positionAt(0),
            doc.positionAt(doc.getText().length)
          ),
          res.stdout
        ),
      ]);
    });
  });
}

async function openDataBook(uri) {
  const target =
    uri?.scheme === 'file' ? uri : vscode.window.activeTextEditor?.document?.uri;
  if (!target || target.scheme !== 'file') {
    vscode.window.showInformationMessage(
      'flightzen: open a .flightzen dictionary first'
    );
    return;
  }
  run(['book', target.fsPath], async (res) => {
    if (!res) {
      return;
    }
    if (res.code !== 0) {
      vscode.window.showErrorMessage(
        `flightzen book: ${res.stderr.trim() || 'failed'}`
      );
      return;
    }
    const doc = await vscode.workspace.openTextDocument({
      language: 'markdown',
      content: res.stdout,
    });
    await vscode.commands.executeCommand('markdown.showPreview', doc.uri);
  });
}

function activate(context) {
  collection = vscode.languages.createDiagnosticCollection('flightzen');
  context.subscriptions.push(collection);

  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider(
      'flightzen',
      { provideDocumentFormattingEdits: formatDocument }
    ),
    vscode.commands.registerCommand('flightzen.lint', () => {
      const doc = vscode.window.activeTextEditor?.document;
      if (doc) {
        lintDocument(doc);
      }
    }),
    vscode.commands.registerCommand('flightzen.openDataBook', openDataBook),
    vscode.workspace.onDidOpenTextDocument(lintDocument),
    vscode.workspace.onDidSaveTextDocument(lintDocument),
    vscode.workspace.onDidCloseTextDocument((doc) =>
      collection.delete(doc.uri)
    ),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration('flightzen')) {
        warnedMissing = false;
        lintAll();
      }
    })
  );

  lintAll();
}

function deactivate() {
  if (collection) {
    collection.dispose();
  }
}

module.exports = { activate, deactivate };
