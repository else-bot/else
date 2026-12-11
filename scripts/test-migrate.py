#!/usr/bin/env python3
"""Exercise `elsebot migrate` and `elsebot restore` between two disposable installations."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[1]
SET = '20261209T000000000Z-0a1b2c3d'


def executable(path, source):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(source)
    path.chmod(0o755)


def bundle(key):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode='w') as tar:
        for name, data in ((f'backups/{SET}/complete.json', b'{}'),
                           ('backups/chunks/sk1-00/aa', b'chunk'),
                           ('secret-key', key.encode())):
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o600
            tar.addfile(info, io.BytesIO(data))
    return out.getvalue()


class Installation:
    """One installation under its own HOME, run by a stub systemd whose health
    endpoint answers only while the stub service is started."""

    def __init__(self, root, name, port, stubs):
        self.home = root / name / 'home dir'
        self.path = self.home / '.else'
        self.cli = self.path / 'bin/elsebot'
        self.config = self.path / 'config'
        self.data = self.path / 'data'
        self.events = self.path / 'events'
        self.running = self.path / 'running'
        self.cli.parent.mkdir(parents=True)
        shutil.copy2(ROOT / 'scripts/elsebot', self.cli)
        link = self.home / '.local/bin/elsebot'
        link.parent.mkdir(parents=True)
        link.symlink_to(self.cli)
        self.config.mkdir()
        (self.config / 'elsebot.env').write_text('ELSEBOT_MANAGER=systemd\nELSEBOT_AUTOSTART=1\n')
        self.data.mkdir()
        (self.data / 'owner-token').write_text(f'{name}-token')
        (self.data / 'secret-key').write_text(f'{name}-key')
        (self.config / '.env').write_text(
            f'DATABASE_URL=sqlite://{self.data}/else.sqlite3\n'
            f'ELSE_API_BIND=127.0.0.1:{port}\n'
            f'ELSE_DATA_DIR="{self.data}"\n'
            f'ELSE_BOTS_DIR="{self.path}/bots"\n'
            f'export SECRET_KEY_FILE = "{self.data}/secret-key"\n'
            'ELSE_MSB_BIN=/usr/bin/msb\n')
        (self.path / 'server-current').symlink_to('versions/server')
        self.api = self.path / 'versions/server/bin/else-api'
        executable(self.api, r'''#!/bin/bash
set -eu
ELSE_HOME="$(cd "$(dirname "$0")/../.." && pwd)"
case "$1" in
--version) echo "else-api 0.0.200" ;;
backup)
	[ ! -f "$ELSE_HOME/backup-fails" ] || exit 1
	mkdir -p "$ELSE_HOME/data/backups/$SET"
	echo "backup set: $ELSE_HOME/data/backups/$SET" ;;
export-set)
	echo "export $2" >>"$ELSE_HOME/events"
	cat "$ELSE_HOME/bundle.tar" ;;
restore)
	echo "restore $2 $3 $4 key=$(cat "$SECRET_KEY_FILE") chunk=$(cat "$(dirname "$2")/chunks/sk1-00/aa")" >>"$ELSE_HOME/events"
	mkdir -m 700 "$4"
	echo fresh-token >"$4/owner-token"
	echo "warning: run: else-api upgrade-computer --from-disk 0a1b" ;;
*) exit 2 ;;
esac
''')
        self.env = dict(os.environ, HOME=str(self.home), ELSE_HOME=str(self.path),
                        XDG_CONFIG_HOME=str(self.home / '.config'), SET=SET,
                        PATH=f'{stubs}:{os.environ["PATH"]}')
        for key in ('ELSE_DATA_DIR', 'DATABASE_URL', 'SECRET_KEY', 'SECRET_KEY_FILE'):
            self.env.pop(key, None)

    def run(self, *args, stdin=None):
        return subprocess.run(['bash', str(self.cli), *args], env=self.env, input=stdin,
                              capture_output=True, timeout=60)

    def settings(self):
        return (self.config / '.env').read_text()


class Migration(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        stubs = root / 'stubs'
        executable(stubs / 'systemctl', r'''#!/bin/sh
case "$*" in
*" start "*)
	if [ -f "$HOME/.else/broken" ] && grep -q /data- "$HOME/.else/config/.env"; then exit 1; fi
	touch "$HOME/.else/running" ;;
*" stop "*) rm -f "$HOME/.else/running" ;;
*is-active*) [ -f "$HOME/.else/running" ] ;;
esac
''')
        self.servers = []
        installs = []
        for name in ('source', 'target'):
            holder = {}

            class Health(BaseHTTPRequestHandler):
                def do_GET(self):
                    self.send_response(200 if holder['install'].running.exists() else 503)
                    self.end_headers()

                def log_message(self, *_):
                    pass

            server = ThreadingHTTPServer(('127.0.0.1', 0), Health)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
            holder['install'] = Installation(root, name, server.server_address[1], stubs)
            installs.append(holder['install'])
        self.source, self.target = installs
        (self.source.path / 'bundle.tar').write_bytes(bundle('source-key'))
        target_home = self.target.home
        executable(stubs / 'ssh', f'''#!/bin/bash
[ "$1" != -n ] || {{ shift; exec </dev/null; }}
[ "$1" = new-host ] || exit 255
env -u ELSE_HOME HOME="{target_home}" bash -c "$2" || exit
case "$2" in *--check) exit 0 ;; esac
[ ! -f "{target_home}/.else/drop-connection" ] || exit 255
''')
        self.source.running.touch()
        self.target.running.touch()

    def test_migrate_moves_the_set_and_key_and_switches_the_target(self):
        result = self.source.run('migrate', '--to', 'new-host', '--yes')
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        self.assertIn(b'upgrade-computer --from-disk 0a1b', result.stdout,
                      "the target's restore warnings reach the person migrating")
        self.assertFalse(self.source.running.exists(), 'the source stays stopped')
        self.assert_source_kept_stopped()
        self.assertTrue(self.target.running.exists())
        new = self.target.path / f'data-{SET}'
        self.assertEqual(
            self.target.events.read_text(),
            f'restore {(self.target.path / "migrations").resolve()}/'
            f'{self._incoming()}/backups/{SET} {new}/else.sqlite3 {new} key=source-key chunk=chunk\n')
        self.assertEqual(self.target.settings(),
                         f'ELSE_API_BIND=127.0.0.1:{self._port(self.target)}\n'
                         'ELSE_MSB_BIN=/usr/bin/msb\n'
                         f'DATABASE_URL="sqlite://{new}/else.sqlite3"\n'
                         f'ELSE_DATA_DIR="{new}"\n'
                         f'ELSE_BOTS_DIR="{new}/projects"\n',
                         'every spelling of a replaced setting is gone, so the old one cannot win')
        self.assertEqual((new / 'owner-token').read_text(), 'target-token',
                         "the target's app connection keeps working")
        self.assertTrue((new / 'projects').is_dir())
        installer_data = subprocess.run(
            ['bash', '-c', 'source "$1"; printf %s "$DATA"', 'test', str(ROOT / 'install.sh')],
            env=self.target.env, capture_output=True, text=True, check=True).stdout
        self.assertEqual(installer_data, str(new), 'the next update keeps the guest image with the restored data')
        self.assertIn(f'export SECRET_KEY_FILE = "{self.target.data}/secret-key"',
                      (self.target.config / f'.env.before-{SET}').read_text())
        self.assertEqual(list((self.target.path / 'migrations').iterdir()), [],
                         'the received copy and its key are removed after the switch')

    def assert_source_kept_stopped(self):
        self.assertEqual((self.source.config / 'moved').read_text(), 'new-host\n')
        self.assertIn('ELSEBOT_AUTOSTART=0', (self.source.config / 'elsebot.env').read_text())
        result = self.source.run('start')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'this server moved to new-host', result.stderr)
        self.assertFalse(self.source.running.exists())

    def test_a_dropped_connection_after_the_switch_keeps_the_source_stopped(self):
        (self.target.path / 'drop-connection').touch()
        result = self.source.run('migrate', '--to', 'new-host', '--yes')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'may have switched already', result.stderr)
        self.assertIn(f'/data-{SET}', self.target.settings())
        self.assertTrue(self.target.running.exists())
        self.assert_source_kept_stopped()

    def _incoming(self):
        line = self.target.events.read_text()
        return line.split('/migrations/')[1].split('/')[0]

    def _port(self, install):
        return install.settings().split('ELSE_API_BIND=127.0.0.1:')[1].split('\n')[0]

    def test_a_failed_backup_restarts_the_source_and_sends_nothing(self):
        (self.source.path / 'backup-fails').touch()
        result = self.source.run('migrate', '--to', 'new-host', '--yes')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'the backup failed', result.stderr)
        self.assertTrue(self.source.running.exists())
        self.assertFalse((self.source.config / 'moved').exists())
        self.assertIn('ELSEBOT_AUTOSTART=1', (self.source.config / 'elsebot.env').read_text())
        self.assertFalse(self.source.events.exists())
        self.assertFalse(self.target.events.exists())

    def test_an_unreachable_host_changes_nothing(self):
        result = self.source.run('migrate', '--to', 'other-host', '--yes')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'other-host cannot receive a server', result.stderr)
        self.assertTrue(self.source.running.exists())
        self.assertFalse(self.source.events.exists())

    def test_restore_returns_to_the_previous_data_when_the_api_rejects_the_restored_one(self):
        before = self.target.settings()
        received = self.target.path / 'received'
        tarfile.open(fileobj=io.BytesIO(bundle('old-key'))).extractall(received)
        (self.target.path / 'broken').touch()
        result = self.target.run('restore', str(received / 'backups' / SET), '--yes')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'the API runs on its previous data', result.stderr)
        self.assertEqual(self.target.settings(), before)
        self.assertTrue(self.target.running.exists())
        self.assertIn('key=old-key', self.target.events.read_text(),
                      'the key two levels above the set is used')
        self.assertTrue((self.target.path / f'data-{SET}').is_dir(), 'the restore is kept')

    def test_restore_resolves_a_relative_key_from_the_callers_directory(self):
        received = self.target.path / 'received'
        tarfile.open(fileobj=io.BytesIO(bundle('unused'))).extractall(received)
        (self.target.home / 'old.key').write_text('relative-key')
        result = subprocess.run(['bash', str(self.target.cli), 'restore', str(received / 'backups' / SET),
                                 '--secret-key', 'old.key', '--yes'], env=self.target.env,
                                cwd=self.target.home, capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        self.assertIn('key=relative-key', self.target.events.read_text())

    def test_restore_needs_confirmation_without_yes(self):
        received = self.target.path / 'received'
        tarfile.open(fileobj=io.BytesIO(bundle('k'))).extractall(received)
        result = self.target.run('restore', str(received / 'backups' / SET), stdin=b'')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'pass --yes', result.stderr)
        self.assertFalse(self.target.events.exists())


if __name__ == '__main__':
    unittest.main()
