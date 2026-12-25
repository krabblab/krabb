"""Every Krabb out there accepts only files signed by these workflows, from this branch."""

from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / '.github/workflows'
USES = re.compile(r'^\s*(?:- )?uses:\s*(\S+)(.*)$', re.MULTILINE)

# What a proof names as its signer. Changing one locks out every Krabb released before, which
# then refuses to update. See Provenance in krabb-handbook/release.md.
RELEASE = 'publish.yml'
INDEX = 'index.yml'
BRANCH = 'main'


def workflow(name):
    return (WORKFLOWS / name).read_text()


def callers(name):
    """The workflows that use the workflow NAME, in whatever way they write it."""

    return {path.name for path in WORKFLOWS.glob('*.yml')
            if re.search(rf'uses:.*/{re.escape(name)}\b', path.read_text())}


def jobs(name):
    """The text of each job of the workflow NAME."""

    parts = re.split(r'^  (\w+):$', workflow(name).split('\njobs:\n')[1], flags=re.MULTILINE)

    return dict(zip(parts[1::2], parts[2::2]))


class Provenance(unittest.TestCase):
    def test_only_the_release_and_the_index_workflow_sign(self):
        signers = {path.name for path in WORKFLOWS.glob('*.yml')
                   if 'uses: actions/attest@' in path.read_text()}

        self.assertEqual(signers, {RELEASE, INDEX})

        # A signer started by itself could sign from any branch or with any files.
        for name in signers:
            triggers = workflow(name).split('\non:\n')[1].split('\npermissions:\n')[0]

            self.assertEqual(re.findall(r'^  (\w+):', triggers, re.MULTILINE), ['workflow_call'])

    def test_a_job_that_signs_first_refuses_every_other_branch(self):
        signing = [(name, job, text) for name in [RELEASE, INDEX]
                   for job, text in jobs(name).items() if 'id-token: write' in text
                   and 'steps:' in text]

        self.assertEqual([job for _, job, _ in signing], ['plugins', 'krabb', 'index'])

        for name, job, text in signing:
            with self.subTest(workflow=name, job=job):
                first = text.split('    steps:\n')[1].split('\n\n')[0]

                self.assertIn('- name: Require Main', first)
                self.assertIn(f"if: github.ref != 'refs/heads/{BRANCH}'", first)
                self.assertTrue(first.endswith('exit 1'))
                self.assertNotIn('continue-on-error', text)

    def test_both_are_reached_from_main_only(self):
        self.assertEqual(callers(RELEASE), {'release.yml'})
        self.assertEqual(callers(INDEX), {RELEASE, 'withdraw.yml', 'protocol.yml'})

        plan = (ROOT / 'krabb-scripts/plan.sh').read_text()

        self.assertIn(f'"$KRABB_REF" != refs/heads/{BRANCH} ]]', plan)
        self.assertIn(f'commits/{BRANCH}"', plan)
        self.assertIn("needs.plan.outputs.publish == 'true'", jobs('release.yml')['publish'])

        for name in ['withdraw', 'protocol']:
            first = jobs(f'{name}.yml')[name].split('    steps:\n')[1].split('      - ')[1]

            self.assertIn(f"if: github.ref != 'refs/heads/{BRANCH}'", first)
            self.assertIn('exit 1', first)
            self.assertIn(f'needs: {name}\n', jobs(f'{name}.yml')['index'])

    def test_the_index_is_signed_by_one_run_at_a_time_and_checked_each_time(self):
        text = workflow(INDEX)

        self.assertIn('concurrency:\n  group: sign-index\n  cancel-in-progress: false\n', text)

        # The callers hold a group with another name, or each would wait for itself.
        for name in ['release.yml', 'withdraw.yml', 'protocol.yml']:
            self.assertNotIn('sign-index', workflow(name))

        check = text.split('- name: Check That Everybody Can Download It')[1].split('- name:')[0]

        self.assertIn('plugins.py reachable', check)
        self.assertNotIn('if:', check)

    def test_nothing_is_released_after_plugins_or_the_index_failed(self):
        index, release = jobs(RELEASE)['index'], jobs(RELEASE)['krabb']

        self.assertIn('needs: plugins\n', index)
        self.assertIn("needs.plugins.result != 'failure'", index)
        self.assertIn('needs: [plugins, index]\n', release)
        self.assertIn("!contains(needs.*.result, 'failure')", release)

    def test_the_proof_is_signed_before_and_published_with_the_files(self):
        release = workflow(RELEASE)

        steps = [release.index(text) for text in [
            'name: Attest The Release', 'subject-path: release/*', 'name: Attach The Proof',
            '"release/krabb-v$KRABB_VERSION.sigstore.json"', 'gh release create', '--draft=false',
        ]]

        self.assertEqual(steps, sorted(steps))

    def test_every_action_is_pinned_to_a_commit(self):
        for path in sorted(WORKFLOWS.glob('*.yml')):
            for name, comment in USES.findall(path.read_text()):
                if name.startswith('./'):
                    continue

                with self.subTest(workflow=path.name, action=name):
                    self.assertRegex(name, r'@[0-9a-f]{40}$')
                    self.assertRegex(comment, r'^ # \S+')


if __name__ == '__main__':
    unittest.main()
