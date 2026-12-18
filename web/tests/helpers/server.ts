import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const REPO_ROOT = resolve(import.meta.dirname, '../../..');
const WEB_DIST = resolve(REPO_ROOT, 'web/dist');
const FIXTURES_DIR = resolve(REPO_ROOT, 'tests/fixtures');

export type ServerKind = 'artflow' | 'custom_node' | 'ui_test_server';

function binaryPath(kind: ServerKind): string {
  const ext = process.platform === 'win32' ? '.exe' : '';
  const targetDir = process.env.CARGO_TARGET_DIR
    ? resolve(process.env.CARGO_TARGET_DIR)
    : resolve(REPO_ROOT, 'target');
  const bin =
    kind === 'artflow'
      ? join(targetDir, 'debug', `artflow${ext}`)
      : join(targetDir, 'debug', 'examples', `${kind}${ext}`);
  if (!existsSync(bin)) {
    const args =
      kind === 'artflow'
        ? ['build', '--bin', 'artflow']
        : ['build', '--example', kind];
    execFileSync('cargo', args, { cwd: REPO_ROOT, stdio: 'inherit' });
  }
  return bin;
}

function runGit(cwd: string, args: string[]) {
  execFileSync('git', args, { cwd, stdio: 'pipe' });
}

export interface FixtureServer {
  url: string;
  repoDir: string;
  dataDir: string;
  stop: () => Promise<void>;
}

export interface StartServerOptions {
  fixture: string;
  server?: ServerKind;
  /** Optional target to build offline before starting the viewer. */
  buildTarget?: string;
  /** Extra CLI arguments passed to `view` or `ui_test_server`. */
  extraArgs?: string[];
}

export async function startFixtureServer(opts: StartServerOptions): Promise<FixtureServer> {
  const kind: ServerKind = opts.server ?? 'artflow';
  const bin = binaryPath(kind);
  const srcFixture = join(FIXTURES_DIR, opts.fixture);
  if (!existsSync(srcFixture)) {
    throw new Error(`Unknown fixture "${opts.fixture}" (${srcFixture})`);
  }

  const rootTmp = mkdtempSync(join(tmpdir(), `artflow-e2e-${opts.fixture}-`));
  const repoDir = join(rootTmp, 'repo');
  const dataDir = join(rootTmp, 'data');
  cpSync(srcFixture, repoDir, { recursive: true });

  // Initialize a clean isolated Git repo matching framework_tests.rs conventions.
  runGit(repoDir, ['init']);
  runGit(repoDir, ['config', 'user.name', 'Artflow Test']);
  runGit(repoDir, ['config', 'user.email', 'test@artflow.invalid']);
  runGit(repoDir, ['config', 'commit.gpgsign', 'false']);
  runGit(repoDir, ['config', 'core.autocrlf', 'false']);
  runGit(repoDir, ['add', '.']);
  runGit(repoDir, ['commit', '-m', 'Initial fixture']);

  const manifest = join(repoDir, 'artflow.yml');
  const env = {
    ...process.env,
    ARTFLOW_DATA_DIR: dataDir,
    ARTFLOW_WEB_DIST: WEB_DIST,
  };

  if (opts.buildTarget) {
    const buildBin = kind === 'ui_test_server' ? binaryPath('artflow') : bin;
    execFileSync(buildBin, ['--manifest', manifest, 'build', opts.buildTarget], {
      cwd: repoDir,
      env,
      stdio: 'pipe',
    });
  }

  const args =
    kind === 'ui_test_server'
      ? ['--manifest', manifest, '--port', '0', '--web-dist', WEB_DIST, ...(opts.extraArgs ?? [])]
      : [
          '--manifest',
          manifest,
          'view',
          '--port',
          '0',
          '--web-dist',
          WEB_DIST,
          ...(opts.extraArgs ?? []),
        ];

  const child: ChildProcess = spawn(bin, args, {
    cwd: repoDir,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
  });

  const url = await new Promise<string>((resolveUrl, rejectUrl) => {
    let stdout = '';
    let stderr = '';
    const timer = setTimeout(() => {
      rejectUrl(
        new Error(`Timed out waiting for ${kind} viewer.\nstdout:\n${stdout}\nstderr:\n${stderr}`)
      );
    }, 20_000);

    child.stdout?.on('data', (chunk: Buffer) => {
      stdout += chunk.toString('utf8');
      const match = stdout.match(/Artflow viewer running at (http:\/\/127\.0\.0\.1:\d+)/);
      if (match) {
        clearTimeout(timer);
        resolveUrl(match[1]);
      }
    });
    child.stderr?.on('data', (chunk: Buffer) => {
      stderr += chunk.toString('utf8');
    });
    child.once('exit', (code) => {
      clearTimeout(timer);
      rejectUrl(
        new Error(`${kind} exited early (code ${code}).\nstdout:\n${stdout}\nstderr:\n${stderr}`)
      );
    });
  });

  const stop = async () => {
    if (child.exitCode === null && !child.killed) {
      child.kill();
      await new Promise<void>((res) => {
        const t = setTimeout(res, 2_000);
        child.once('exit', () => {
          clearTimeout(t);
          res();
        });
      });
    }
    try {
      rmSync(rootTmp, { recursive: true, force: true });
    } catch {
      // Best-effort temp cleanup on Windows file handles.
    }
  };

  return { url, repoDir, dataDir, stop };
}
