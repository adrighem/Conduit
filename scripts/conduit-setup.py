"""Generate a portable Slack setup page from the same user scopes as Conduit."""
import argparse
import html
import json
from pathlib import Path
import re
from urllib.parse import urlencode

ROOT = Path(__file__).resolve().parents[1]
# Only documented Events API subscriptions. RTM also sends other internal events.
EVENTS = """message.channels message.groups message.im message.mpim
reaction_added reaction_removed user_change user_huddle_changed
channel_archive channel_created channel_deleted channel_left channel_rename channel_unarchive
group_archive group_left group_rename group_unarchive im_created
member_joined_channel member_left_channel file_change file_deleted""".split()


def manifest():
    auth = (ROOT / 'src/auth.rs').read_text()
    scopes = re.findall(r'"([\w.]+:[\w.]+)"', auth.split('pub const DEFAULT_USER_SCOPES:', 1)[1].split('];', 1)[0])
    port = re.search(r'pub const DEFAULT_REDIRECT_PORT: u16 = (\d+);', auth)[1]
    callback = re.search(r'format!\("(http://127.0.0.1:\{\}/[^"]+)", self.redirect_port', auth)[1]
    if not scopes or len(scopes) != len(set(scopes)):
        raise ValueError('Check DEFAULT_USER_SCOPES in src/auth.rs')
    return {
        'display_information': {'name': 'Conduit Desktop'},
        'oauth_config': {
            'redirect_urls': [callback.format(port)],
            'scopes': {'user': scopes},
            'pkce_enabled': True,
        },
        'settings': {
            'socket_mode_enabled': True,
            'event_subscriptions': {'user_events': EVENTS},
            'org_deploy_enabled': False,
            'token_rotation_enabled': False,
        },
    }


def setup_url(config):
    return 'https://api.slack.com/apps?' + urlencode({
        'new_app': 1, 'manifest_json': json.dumps(config, separators=(',', ':'))
    })


def setup_page(config):
    url = setup_url(config)
    return f"""<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Conduit · Slack setup</title>
<style>
:root{{color-scheme:light dark;font:17px/1.58 system-ui,sans-serif}}
body{{margin:5vh auto;padding:0 1.2rem;max-width:42rem}}
h1,h2{{line-height:1.15;letter-spacing:-.03em}}h2{{font-size:1.23rem;margin-top:1.7rem}}
header{{color:#9165dd;font-weight:750;letter-spacing:.14em;font-size:.8rem}}
section,details{{border:1px solid #8886;border-radius:16px;padding:1rem;margin:1.3rem 0}}
section h2{{margin:0}}p{{margin:.7rem 0}}li{{margin:.8rem 0}}
a{{color:light-dark(#5c2bb5,#c8afff)}}.button{{display:inline-block;background:#6238bd;color:white;
font-weight:650;border-radius:10px;padding:.65rem 1rem;text-decoration:none;margin:.4rem 0}}
summary{{cursor:pointer;font-weight:600}}pre{{overflow:auto;font-size:.85rem}}
</style>
<header>CONDUIT / DESKTOP</header>
<h1>Connect to Slack</h1>
<section><h2>Reinstalling on the same workspace?</h2>
<p>Reuse your <a href="https://api.slack.com/apps">existing Conduit Desktop app</a>.
If Conduit is already signed in and shows <b>Online using Socket Mode</b> in Preferences, you’re done.
Otherwise start at step 1 below. Your app’s permissions and subscriptions stay in Slack.</p></section>
<h2>Setting up a new Slack app?</h2>
<p>Choose your workspace, review the permissions and click <b>Create</b>.
This configures {len(config['oauth_config']['scopes']['user'])} user permissions, PKCE, Socket Mode and {len(EVENTS)} event subscriptions.
No bot or Slack CLI is needed.</p>
<a class="button" href="{html.escape(url)}">Create Conduit Desktop in Slack ↗</a>
<h2>Finish connecting</h2>
<ol>
<li>In Slack’s <b>Basic Information</b>, copy the <b>Client ID</b>. Enter it in Conduit, choose <b>Connect Workspace</b> and approve access in Slack.</li>
<li>If live updates aren’t configured, open <b>Basic Information → App-Level Tokens → Generate Token and Scopes</b>. Give the token a device name, select only <code>connections:write</code> and generate it. Skip generation if you already have the app token for this device.</li>
<li>Paste the <code>xapp-</code> token directly into <b>Conduit → Preferences → Realtime updates</b>, apply it and fully quit and reopen Conduit. Keep the token in the system keyring and out of this file.</li>
</ol>
<p><b>Check delivery.</b> Look for <b>Online using Socket Mode</b> in Preferences. Test an incoming DM and a channel message without refreshing.</p>
<details><summary>View or copy the Slack manifest</summary>
<p>If the button opens a blank form, choose <b>Create New App → From an app manifest → JSON</b> and paste this configuration. For existing apps, preserve any custom settings.</p>
<pre>{html.escape(json.dumps(config, indent=2), quote=False)}</pre></details>
<p><small>This page stores no credentials. It contacts Slack only when you follow a link.</small></p>
</html>
"""


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='fail if setup files are stale')
    args = parser.parse_args()
    config = manifest()
    readme = ROOT / 'README.md'
    updated, count = re.subn(
        r'^\[slack-setup\]: .*$', '[slack-setup]: ' + setup_url(config),
        readme.read_text(), flags=re.MULTILINE,
    )
    if count != 1:
        raise SystemExit('Expected one slack-setup link in README.md')
    if updated != readme.read_text():
        if args.check:
            raise SystemExit('Regenerate the README link with python3 scripts/conduit-setup.py')
        readme.write_text(updated)
    for name, content in [('conduit-slack.json', json.dumps(config, indent=2) + '\n'),
                          ('Conduit-Setup.html', setup_page(config))]:
        path = ROOT / 'docs' / name
        if args.check:
            if path.read_text() != content:
                raise SystemExit(f'Regenerate {path} with python3 scripts/conduit-setup.py')
        else:
            path.write_text(content)
