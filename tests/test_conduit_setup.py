"""Offline checks for the portable setup kit. No Slack account required."""
import json
from html.parser import HTMLParser
from pathlib import Path
import subprocess
import sys
import unittest
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parents[1]


class Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.links = []

    def handle_starttag(self, tag, attrs):
        if tag == 'a':
            self.links.append(dict(attrs)['href'])


class SetupTest(unittest.TestCase):
    def test_setup_matches_fork(self):
        subprocess.run([sys.executable, ROOT / 'scripts/conduit-setup.py', '--check'], check=True)

    def test_slack_link(self):
        page = Links()
        page.feed((ROOT / 'docs/Conduit-Setup.html').read_text())
        links = [urlsplit(link) for link in page.links if '?' in link]
        self.assertEqual(len(links), 1)
        link = links[0]
        self.assertEqual((link.scheme, link.netloc, link.path), ('https', 'api.slack.com', '/apps'))
        readme = (ROOT / 'README.md').read_text()
        self.assertIn('[slack-setup]: ' + link.geturl(), readme.splitlines())
        self.assertIn('][slack-setup]', readme)
        query = parse_qs(link.query, strict_parsing=True)
        self.assertEqual(set(query), {'new_app', 'manifest_json'})
        self.assertEqual(query['new_app'], ['1'])
        config = json.loads(query['manifest_json'][0])
        self.assertEqual(config, json.loads((ROOT / 'docs/conduit-slack.json').read_text()))
        self.assertTrue(config['oauth_config']['pkce_enabled'])
        self.assertTrue(config['settings']['socket_mode_enabled'])
        scopes = config['oauth_config']['scopes']
        self.assertEqual(set(scopes), {'user'})
        events = config['settings']['event_subscriptions']['user_events']
        self.assertEqual(len(events), len(set(events)))
        for kind in ('channels', 'groups', 'im', 'mpim'):
            self.assertIn(f'message.{kind}', events)
            self.assertIn(f'{kind}:history', scopes['user'])
        self.assertNotIn('connections:write', scopes['user'])
        self.assertNotRegex(json.dumps(config), r'x(app|ox[a-z])-|client_secret|client_id|team_id')


if __name__ == '__main__':
    unittest.main()
