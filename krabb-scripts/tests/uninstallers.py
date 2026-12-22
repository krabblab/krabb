"""The uninstall scripts remove Krabb software by default and everything only on --purge."""

import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
WINDOWS = os.name == 'nt'
MACOS = platform.system() == 'Darwin'
UNINSTALLER = ROOT / ('uninstall.ps1' if WINDOWS else 'uninstall.sh')
KEY = 'a' * 64

# Every tool that reaches a service manager, keyring, or process table is replaced by a stub
# that records its arguments, so no test can touch the developer's real installation.
TOOLS = ['systemctl', 'launchctl', 'security', 'secret-tool', 'pkill', 'sudo']


class Uninstallers(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix='krabb uninstaller ')

        self.addCleanup(self.directory.cleanup)

        self.root = Path(self.directory.name)
        extension = '.exe' if WINDOWS else ''

        self.bin = self.root / 'prefix/bin'
        self.home = self.root / 'krabb-home'
        programs = ['krabb', 'krabb-daemon', *(['krabb-launcher'] if WINDOWS else [])]
        self.binaries = [self.bin / (name + extension) for name in programs]
        self.calls = self.root / 'calls'
        stubs = self.root / 'stubs'

        self.bin.mkdir(parents=True)
        stubs.mkdir()

        for binary in self.binaries:
            binary.write_text('binary')

        for tool in TOOLS:
            stub = stubs / tool

            stub.write_text(f'#!/bin/sh\nprintf "%s\\n" "{tool} $*" >> "{self.calls}"\nexit 1\n')
            stub.chmod(0o755)

        # Never root, whoever runs the tests, so no admin file of the machine is ever removed.
        self.write(stubs / 'id',
                   '#!/bin/sh\ncase "$1" in -u) echo 1000 ;; *) echo tester ;; esac\n')

        (stubs / 'id').chmod(0o755)

        self.stubs = stubs

        for name in ['plugins/echo/bin/krabb-plugin-echo', 'cache/index.json',
                     'updates/v0.2.0/krabb.tar.gz', 'updates/recovery/point.json',
                     'config.toml', 'plugins.lock', 'data/sessions/index.json']:
            self.write(self.home / name, name)

        self.write(self.home / 'credentials.json', json.dumps({
            'format': 'krabb.credentials.v1', 'backend': 'keyring', 'key_id': KEY,
            'nonce': '', 'ciphertext': ''}))

        self.env = {name: value for name, value in os.environ.items()
                    if not name.startswith('KRABB_') and name != 'XDG_CONFIG_HOME'}

        self.env.update(HOME=str(self.root / 'user'), USERPROFILE=str(self.root / 'user'),
                        XDG_CONFIG_HOME=str(self.root / 'user/.config'),
                        LOCALAPPDATA=str(self.root / 'user/AppData/Local'),
                        KRABB_PREFIX=str(self.root / 'prefix'), KRABB_HOME=str(self.home),
                        KRABB_KEEP_PATH='1', PATH=f'{stubs}{os.pathsep}{os.environ["PATH"]}')

    def write(self, path, content):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def recorded(self):
        return self.calls.read_text() if self.calls.exists() else ''

    def run_uninstaller(self, *args, script=UNINSTALLER, **env):
        executable = shutil.which('pwsh' if WINDOWS else 'sh')

        if not executable:
            self.skipTest('uninstaller interpreter is unavailable')

        command = ([executable, '-NoProfile', '-NonInteractive', '-File'] if WINDOWS
                   else [executable])

        names = {'--purge': '-Purge', '--yes': '-Yes'}
        flags = [names.get(arg, arg) for arg in args] if WINDOWS else list(args)

        return subprocess.run([*command, str(script), *flags], env={**self.env, **env},
                              stdin=subprocess.DEVNULL, capture_output=True, text=True,
                              timeout=30, start_new_session=not WINDOWS)

    def service(self, daemon, environment):
        if MACOS:
            path = self.root / 'user/Library/LaunchAgents/it.airscript.krabb.plist'

            variables = ''.join(f'<key>{name}</key><string>{value}</string>'
                                for name, value in environment.items())

            text = ('<plist version="1.0"><dict><key>Label</key><string>it.airscript.krabb'
                    f'</string><key>ProgramArguments</key><array><string>{daemon}</string>'
                    f'</array><key>EnvironmentVariables</key><dict>{variables}</dict></dict>'
                    '</plist>\n')
        else:
            path = self.root / 'user/.config/systemd/user/krabb.service'

            variables = ''.join(f'Environment="{name}={value}"\n'
                                for name, value in environment.items())

            text = f'[Service]\nExecStart="{daemon}"\n{variables}Restart=always\n'

        self.write(path, text)
        return path

    def test_default_removes_software_and_keeps_data(self):
        result = self.run_uninstaller()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        for binary in self.binaries:
            self.assertFalse(binary.exists(), binary)

        for name in ['cache', 'updates/v0.2.0']:
            self.assertFalse((self.home / name).exists(), name)

        for name in ['plugins/echo/bin/krabb-plugin-echo', 'config.toml', 'credentials.json',
                     'data/sessions/index.json', 'updates/recovery/point.json']:
            self.assertTrue((self.home / name).exists(), name)

        self.assertIn('with your plugins, settings, credentials, and conversations',
                      result.stdout)

        self.assertIn('-Purge' if WINDOWS else '--purge', result.stdout)
        self.assertNotIn('security', self.recorded())
        self.assertNotIn('secret-tool', self.recorded())

    @unittest.skipUnless(WINDOWS, 'only Windows refuses to delete a file that is open')
    def test_a_daemon_binary_released_late_is_still_removed(self):
        daemon = self.binaries[1]

        # Holds the file the way a daemon that is still ending holds its image, and lets go
        # only after krabb.exe, removed just before it, is gone, so the removal must retry.
        holder = subprocess.Popen(
            [sys.executable, '-c', 'import os, sys, time\n'
             'handle = open(sys.argv[1], "rb")\nprint("held", flush=True)\n'
             'deadline = time.monotonic() + 20\n'
             'while os.path.exists(sys.argv[2]) and time.monotonic() < deadline:\n'
             '    time.sleep(0.1)\n'
             'time.sleep(1)',
             str(daemon), str(self.binaries[0])], stdout=subprocess.PIPE, text=True)

        self.addCleanup(holder.stdout.close)
        self.addCleanup(holder.wait)

        self.assertEqual(holder.stdout.readline().strip(), 'held')

        result = self.run_uninstaller()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(daemon.exists())
        self.assertNotIn('still in use', result.stdout + result.stderr)

    def test_sections_are_separated_by_one_blank_line(self):
        result = self.run_uninstaller()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(result.stdout.startswith('\n'), result.stdout)
        self.assertNotIn('\n\n\n', result.stdout)

        starts = [group.splitlines()[0] for group in result.stdout.strip().split('\n\n')]

        self.assertTrue(starts[0].startswith('[INFO] Removed:'), result.stdout)
        self.assertTrue(any(start.startswith('[INFO] Kept ') for start in starts), result.stdout)
        self.assertTrue(starts[-1].startswith('[INFO] Remove KRABB_* secrets'), result.stdout)

    def test_purge_removes_everything_krabb_created_and_lists_the_rest(self):
        stores = self.root / 'stores'
        project = self.root / 'project'
        database = stores / 'krabb.db'
        memory = stores / 'memory.json'
        records = stores / 'records' / ('b' * 64) / ('c' * 64 + '.md')

        created = [database, stores / 'krabb.db-wal', memory, stores / 'memory.lock',
                   stores / '.memory.json.tmp-1', records]

        unrelated = [project / 'notes.md', stores / 'records/mine/notes.md', stores / 'krabb.lock']

        for path in [*created, *unrelated]:
            self.write(path, 'data')

        result = self.run_uninstaller('--purge', '--yes', KRABB_DB=str(database),
                                      KRABB_MEMORY=str(memory), KRABB_ROOT=str(project))

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.home.exists())

        for path in created:
            self.assertFalse(path.exists(), path)

        for path in unrelated:
            self.assertTrue(path.exists(), path)

        self.assertIn(str(project), result.stdout)

        if not WINDOWS:
            tool = 'security' if MACOS else 'secret-tool'
            calls = [line for line in self.recorded().splitlines() if line.startswith(tool)]

            self.assertEqual(len(calls), 1, self.recorded())
            self.assertIn(f'credentials:{KEY}', calls[0])

    def standard_folders(self):
        user = self.root / 'user'

        if WINDOWS:
            local = user / 'AppData/Local/Krabb'

            return {'config': user / 'AppData/Roaming/Krabb', 'data': local,
                    'cache': local / 'cache'}

        if MACOS:
            support = user / 'Library/Application Support/Krabb'

            return {'config': support, 'data': support, 'logs': user / 'Library/Logs/Krabb',
                    'cache': user / 'Library/Caches/Krabb'}

        return {'config': user / '.config/krabb', 'data': user / '.local/share/krabb',
                'state': user / '.local/state/krabb', 'cache': user / '.cache/krabb'}

    def test_a_home_in_the_standard_folders_is_purged_whole(self):
        for name in ['KRABB_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME']:
            self.env.pop(name, None)

        self.env['APPDATA'] = str(self.root / 'user/AppData/Roaming')
        folders = self.standard_folders()

        for kind, folder in folders.items():
            self.write(folder / f'{kind}.txt', kind)

        self.write(folders['config'] / 'config.toml', 'config')
        self.write(folders['data'] / 'updates/v0.2.0/krabb.tar.gz', 'staged')

        kept = self.run_uninstaller()

        self.assertEqual(kept.returncode, 0, kept.stdout + kept.stderr)
        self.assertFalse(folders['cache'].exists())
        self.assertFalse((folders['data'] / 'updates/v0.2.0').exists())
        self.assertTrue((folders['config'] / 'config.toml').exists())
        self.assertTrue((folders['data'] / 'data.txt').exists())
        self.assertIn('Kept the Krabb home', kept.stdout)
        self.assertIn(str(folders['config']), kept.stdout)

        custom = self.root / 'custom-data'

        self.write(custom / 'sessions.json', 'mine')

        purged = self.run_uninstaller('--purge', '--yes', KRABB_DATA_DIR=str(custom))

        self.assertEqual(purged.returncode, 0, purged.stdout + purged.stderr)

        for folder in folders.values():
            self.assertFalse(folder.exists(), folder)

        self.assertTrue((custom / 'sessions.json').exists())
        self.assertIn(f'{custom} from KRABB_DATA_DIR', purged.stdout)

    @unittest.skipIf(WINDOWS, 'Windows reads the service from the registry')
    def test_a_service_and_a_moved_home_lead_to_the_standard_folders(self):
        for name in ['KRABB_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME']:
            self.env.pop(name, None)

        folders = self.standard_folders()

        for kind, folder in folders.items():
            self.write(folder / f'{kind}.txt', kind)

        self.write(folders['config'] / 'config.toml', 'config')

        # A service names the home and, for a split one, every folder, as Krabb writes it.
        state = folders['logs'] if MACOS else folders['state']
        runtime = (folders['data'] if MACOS else state) / 'run'

        definition = self.service(self.binaries[1], {
            'KRABB_HOME': str(folders['data']), 'KRABB_CONFIG_DIR': str(folders['config']),
            'KRABB_DATA_DIR': str(folders['data']), 'KRABB_STATE_DIR': str(state),
            'KRABB_CACHE_DIR': str(folders['cache']), 'KRABB_RUNTIME_DIR': str(runtime)})

        result = self.run_uninstaller('--purge', '--yes')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(definition.exists())

        for folder in folders.values():
            self.assertFalse(folder.exists(), folder)

        self.assertNotIn('from KRABB_', result.stdout)

    def test_a_krabb_home_that_moved_leads_to_the_standard_folders(self):
        for name in ['XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME']:
            self.env.pop(name, None)

        self.env['APPDATA'] = str(self.root / 'user/AppData/Roaming')
        folders = self.standard_folders()

        self.write(folders['config'] / 'config.toml', 'config')
        self.write(folders['data'] / 'data.txt', 'data')

        # The old folder forwards KRABB_HOME, which still names it, to the standard folders.
        self.write(self.home / 'moved.json', '{}')
        self.write(self.home / 'moved.settled', '')

        result = self.run_uninstaller('--purge', '--yes')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(folders['config'].exists())
        self.assertFalse(folders['data'].exists())
        self.assertFalse(self.home.exists())

    def test_the_old_folder_of_an_unfinished_move_is_purged(self):
        for name in ['KRABB_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME']:
            self.env.pop(name, None)

        self.env['APPDATA'] = str(self.root / 'user/AppData/Roaming')
        folders = self.standard_folders()

        # Until the move is finished, the old folder keeps a full copy of the home.
        self.write(self.home / 'moved.json', '{}')

        self.write(folders['data'] / 'migrated.json', json.dumps(
            {'from': str(self.home), 'moved': ['config.toml'], 'created': 1}, indent=2))

        result = self.run_uninstaller('--purge', '--yes')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(folders['data'].exists())
        self.assertFalse(self.home.exists())

    def test_purge_without_confirmation_removes_nothing(self):
        result = self.run_uninstaller('--purge')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('-Yes' if WINDOWS else '--yes', result.stderr)

        for binary in self.binaries:
            self.assertTrue(binary.exists(), binary)

        self.assertTrue((self.home / 'config.toml').exists())

    def test_a_folder_that_is_not_a_krabb_home_is_never_deleted(self):
        folder = self.root / 'user'

        self.write(folder / 'cache/mine.txt', 'mine')

        result = self.run_uninstaller('--purge', '--yes', KRABB_HOME=str(folder))

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((folder / 'cache/mine.txt').exists())
        self.assertIn('does not look like a Krabb home', result.stdout)

    def test_a_folder_that_climbs_out_of_the_home_is_never_deleted(self):
        outside = self.root / 'documents'
        climbing = os.path.join(str(self.home), '..', 'documents')

        self.write(outside / 'mine.txt', 'mine')

        for flags in ([], ['--purge', '--yes']):
            result = self.run_uninstaller(*flags, KRABB_CACHE_DIR=climbing,
                                          KRABB_DATA_DIR=climbing)

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertTrue((outside / 'mine.txt').exists(), flags)

    def test_a_home_whose_own_path_climbs_is_still_krabbs(self):
        climbing = os.path.join(str(self.home.parent), 'elsewhere', '..', self.home.name)

        (self.home.parent / 'elsewhere').mkdir()

        plain = self.run_uninstaller(KRABB_HOME=climbing)

        self.assertEqual(plain.returncode, 0, plain.stdout + plain.stderr)
        self.assertFalse((self.home / 'cache').exists())
        self.assertTrue((self.home / 'config.toml').exists())

        result = self.run_uninstaller('--purge', '--yes', KRABB_HOME=climbing)

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.home / 'config.toml').exists())

    def test_a_cache_set_to_the_home_does_not_take_the_data_along(self):
        for spelling in ['', os.sep, os.sep * 2, os.sep + '.']:
            result = self.run_uninstaller(KRABB_CACHE_DIR=str(self.home) + spelling)

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertTrue((self.home / 'config.toml').exists(), spelling)
            self.assertTrue((self.home / 'credentials.json').exists(), spelling)

    def test_nothing_installed_says_so(self):
        shutil.rmtree(self.bin.parent if WINDOWS else self.bin)
        shutil.rmtree(self.home)

        result = self.run_uninstaller()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('Krabb was not found, so nothing was removed.', result.stdout)

    @unittest.skipIf(WINDOWS, 'Windows registers one machine-wide service')
    def test_the_service_of_another_krabb_is_kept(self):
        other = self.root / 'elsewhere/bin/krabb-daemon'
        definition = self.service(other, {'KRABB_HOME': str(self.home)})

        result = self.run_uninstaller('--purge', '--yes')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(definition.exists())
        self.assertIn(f'the service of the Krabb at {other}', result.stdout)
        self.assertNotIn('disable', self.recorded())
        self.assertNotIn('bootout', self.recorded())

    @unittest.skipIf(WINDOWS, 'Windows reads the service from the registry')
    def test_the_installed_service_names_the_home_to_purge(self):
        served = self.root / 'served-home'

        self.write(served / 'config.toml', 'served')

        definition = self.service(self.binaries[1], {'KRABB_HOME': str(served)})

        self.env.pop('KRABB_HOME')

        result = self.run_uninstaller('--purge', '--yes')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(definition.exists())
        self.assertFalse(served.exists())
        self.assertTrue((self.home / 'config.toml').exists())

    @unittest.skipIf(WINDOWS, 'Windows registers an admin task instead of a sudo rule')
    def test_the_sudo_rule_is_left_to_an_administrator_with_the_command(self):
        sudo = self.stubs / 'sudo'

        sudo.write_text('#!/bin/sh\nprintf "    (root) NOPASSWD: /usr/bin/apt-get\\n"\n')

        result = self.run_uninstaller()

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        self.assertIn('an administrator removes them with `sudo rm -f /etc/sudoers.d/krabb',
                      result.stdout)

    def run_under_sudo(self, owner, invoker):
        # The real admin paths hold no spaces, and the script relies on that.
        admin = tempfile.TemporaryDirectory(prefix='krabb-admin-')

        self.addCleanup(admin.cleanup)

        rule = Path(admin.name) / 'sudoers.d/krabb'
        helper = Path(admin.name) / 'PrivilegedHelperTools/it.airscript.krabb.elevate'
        script = self.root / 'uninstall.sh'

        self.write(rule, f'# Written by krabb init preset.\n{owner} ALL=(root) NOPASSWD: '
                         '/usr/bin/apt-get\n')

        # A copy aimed at test folders, since a run as root would remove the machine's own files.
        text = UNINSTALLER.read_text()
        text = text.replace('/etc/sudoers.d/krabb', str(rule))

        text = text.replace('/Library/PrivilegedHelperTools/it.airscript.krabb.elevate',
                            str(helper))

        script.write_text(text)

        self.write(self.stubs / 'id',
                   '#!/bin/sh\ncase "$1" in -u) echo 0 ;; *) echo root ;; esac\n')

        (self.stubs / 'id').chmod(0o755)

        result = self.run_uninstaller(script=script, SUDO_USER=invoker)

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        return rule, result

    @unittest.skipIf(WINDOWS, 'Windows registers an admin task instead of a sudo rule')
    def test_under_sudo_the_rule_of_the_person_who_ran_it_is_removed(self):
        rule, result = self.run_under_sudo('tester', 'tester')

        self.assertFalse(rule.exists(), result.stdout)
        self.assertNotIn('another user', result.stdout)

    @unittest.skipIf(WINDOWS, 'Windows registers an admin task instead of a sudo rule')
    def test_under_sudo_a_name_is_matched_as_text_and_not_as_a_pattern(self):
        for invoker in ['t.ster', 'te*', 'tester$(id)']:
            with self.subTest(invoker=invoker):
                rule, result = self.run_under_sudo('tester', invoker)

                self.assertTrue(rule.exists(), result.stdout)
                self.assertIn('the sudo rule of another user', result.stdout)

    @unittest.skipIf(WINDOWS, 'the stubbed keyring tools are Unix commands')
    def test_purge_removes_the_keyring_entry_of_every_credentials_copy(self):
        copy = self.root / 'user/service.credentials.json'
        other = 'd' * 64

        self.write(copy, json.dumps({'backend': 'keyring', 'key_id': other}, indent=2))

        self.service(self.binaries[1],
                     {'KRABB_HOME': str(self.home), 'KRABB_CREDENTIALS': str(copy)})

        result = self.run_uninstaller('--purge', '--yes')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        tool = 'security' if MACOS else 'secret-tool'
        calls = [line for line in self.recorded().splitlines() if line.startswith(tool)]

        self.assertEqual(len(calls), 2, self.recorded())
        self.assertTrue(any(f'credentials:{KEY}' in call for call in calls), calls)
        self.assertTrue(any(f'credentials:{other}' in call for call in calls), calls)
        self.assertFalse(copy.exists())


if __name__ == '__main__':
    unittest.main()
