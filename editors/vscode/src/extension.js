// Zedora Language Support — VS Code extension entry point.
// Starts `zedora-lsp` and wires it to the LSP client.
const vscode = require('vscode');
const { LanguageClient, TransportKind } = require('vscode-languageclient');

let client;

function activate(context) {
    const config = vscode.workspace.getConfiguration('zedora');
    const lspPath = config.get('lsp.path', 'zedora-lsp');
    client = new LanguageClient(
        'zedora',
        'Zedora Language Server',
        {
            command: lspPath,
            args: [],
            transport: TransportKind.stdio,
        },
        {
            documentSelector: [{ scheme: 'file', language: 'zedora' }],
            synchronize: {
                fileEvents: vscode.workspace.createFileSystemWatcher('**/*.zda'),
            },
        }
    );
    context.subscriptions.push(client.start());

    // `zedora: build current file` command
    context.subscriptions.push(vscode.commands.registerCommand('zedora.buildFile', async () => {
        const ed = vscode.window.activeTextEditor;
        if (!ed) return;
        const zedoraPath = config.get('path', 'zedora');
        const { execFile } = require('child_process');
        execFile(zedoraPath, ['build', ed.document.fileName], (err, stdout, stderr) => {
            const ch = vscode.window.createOutputChannel('Zedora');
            ch.show();
            ch.append(stdout + stderr);
        });
    }));
}

function deactivate() {
    if (client) return client.stop();
    return undefined;
}

module.exports = { activate, deactivate };
