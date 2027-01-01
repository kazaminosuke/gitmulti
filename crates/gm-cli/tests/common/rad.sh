#!/bin/sh
# Imitates `rad` 1.12.0 with a real key and the real `ssh-add`. The node runs while $HOME/node exists.
# The tests of the window use it too.
d=$HOME/.radicle; key=$d/keys/radicle
open() { ssh-keygen -y -P "$1" -f "$key" >/dev/null 2>&1 || { echo '✗ Error: could not decrypt secret key: invalid passphrase' >&2; exit 1; }; }
case "$*" in
  path) echo "$d";;
  --version) echo 'rad 1.12.0';;
  'self --did') echo did:key:z6Mkabc;;
  'auth --stdin') read -r p
    [ -n "$SSH_AUTH_SOCK" ] || { echo 'Nothing to do, ssh-agent is not running.'; exit; }
    open "$p"; [ -z "$DEAF" ] || exit 0
    printf '#!/bin/sh\necho "%s"\n' "$p" > "$HOME/ask"; chmod +x "$HOME/ask"
    SSH_ASKPASS="$HOME/ask" SSH_ASKPASS_REQUIRE=force ssh-add -q "$key";;
  'node status') if [ -e "$HOME/node" ]; then echo '✓ Node is running with Node ID z6Mkabc and not configured to listen for inbound connections.'
    else printf 'Node is stopped.\nTo start it, run `rad node start`.\n'; fi;;
  'node start') [ -n "$RAD_PASSPHRASE" ] || { echo '✗ Error: A passphrase is required to read your Radicle key in order to start the node. Unable to continue.' >&2; exit 1; }
    open "$RAD_PASSPHRASE"; touch "$HOME/node";;
  'node stop') rm "$HOME/node";;
  *) echo "unexpected $*" >&2; exit 9;;
esac
