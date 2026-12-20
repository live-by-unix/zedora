// Zedora Debug Adapter — DAP skeleton.
// Zedora v1 debug info is emitted via -g; a full DAP implementation maps
// LLVM debug info to source. This adapter provides launch/attach scaffolding
// and reports capabilities honestly.
const net = require('net');

class ZedoraDebugAdapter {
    constructor() { this.seq = 1; this.buf = Buffer.alloc(0); }
    send(msg) {
        const body = JSON.stringify(msg);
        const header = `Content-Length: ${Buffer.byteLength(body)}\r\n\r\n`;
        process.stdout.write(header + body);
    }
    respond(request, result) {
        this.send({ seq: this.seq++, type: 'response', request_seq: request.seq,
            command: request.command, success: true, body: result });
    }
    event(event, body) { this.send({ seq: this.seq++, type: 'event', event, body }); }
    handle(request) {
        switch (request.command) {
            case 'initialize':
                this.respond(request, {
                    supportsConfigurationDoneRequest: true,
                    supportsFunctionBreakpoints: false,
                    supportsConditionalBreakpoints: true,
                    supportsHitConditionalBreakpoints: false,
                    exceptionBreakpointFilters: [],
                    supportsStepBack: false,
                    supportsSetVariable: false,
                    supportsEvaluateForHovers: false,
                    completionTriggerCharacters: [],
                    supportsModulesRequest: false,
                    additionalModuleColumns: [],
                    supportedChecksumAlgorithms: [],
                    supportsRestartFrame: false,
                    supportsGotoTargetsRequest: false,
                    supportsStepInTargetsRequest: false,
                    supportsCompletionsRequest: false,
                    supportsDataBreakpoints: false,
                    supportsReadMemoryRequest: false,
                    supportsWriteMemoryRequest: false,
                    supportsDisassembleRequest: false,
                    supportsCancelRequest: false,
                    supportsBreakpointLocationsRequest: false,
                    supportsClipboardContext: false,
                    supportsSteppingGranularity: false,
                    supportsInstructionBreakpoints: false,
                    supportsExceptionInfoRequest: false,
                    supportsTerminateThreadsRequest: false,
                    supportsSingleThreadExecutionRequests: false,
                    supportsDataBreakpointBytes: false,
                    supportsNoDebug: false,
                    supportsLogPoints: false,
                    supportsTerminateRequest: true,
                    supportsDelayedStackTraceLoading: false,
                    supportsLoadedSourcesRequest: false,
                    supportsExcludeHostFilter: false,
                    supportsSteppingDynamicFrames: false,
                    supportsSettingSymbolLevels: false
                });
                break;
            case 'launch': case 'attach':
                this.respond(request, {});
                this.event('initialized', {});
                break;
            case 'configurationDone':
                this.respond(request, null);
                break;
            case 'setBreakpoints':
                this.respond(request, { breakpoints: (request.arguments.breakpoints || []).map(() => ({ verified: false })) });
                break;
            case 'threads':
                this.respond(request, { threads: [{ id: 1, name: 'main' }] });
                break;
            case 'stackTrace':
                this.respond(request, { stackFrames: [], totalFrames: 0 });
                break;
            case 'scopes': this.respond(request, { scopes: [] }); break;
            case 'variables': this.respond(request, { variables: [] }); break;
            case 'continue': case 'next': case 'stepIn': case 'stepOut': case 'pause':
                this.respond(request, { allThreadsContinued: true });
                break;
            case 'disconnect': case 'terminate':
                this.respond(request, null);
                break;
            default:
                this.send({ seq: this.seq++, type: 'response', request_seq: request.seq,
                    command: request.command, success: false, message: 'not supported' });
        }
    }
    run() {
        process.stdin.on('data', (chunk) => {
            this.buf = Buffer.concat([this.buf, chunk]);
            for (;;) {
                const idx = this.buf.indexOf('\r\n\r\n');
                if (idx < 0) break;
                const header = this.buf.slice(0, idx).toString();
                const m = /Content-Length: (\d+)/.exec(header);
                if (!m) { this.buf = this.buf.slice(idx + 4); continue; }
                const len = parseInt(m[1], 10);
                if (this.buf.length < idx + 4 + len) break;
                const body = this.buf.slice(idx + 4, idx + 4 + len).toString();
                this.buf = this.buf.slice(idx + 4 + len);
                try { this.handle(JSON.parse(body)); } catch (e) { /* ignore */ }
            }
        });
    }
}

if (require.main === module) new ZedoraDebugAdapter().run();
module.exports = { ZedoraDebugAdapter };
