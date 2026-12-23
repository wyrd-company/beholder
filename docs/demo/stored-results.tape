Output docs/user/assets/stored-results.gif

Require beholder
Require git

Set Shell "bash"
Set FontSize 16
Set Width 1040
Set Height 440
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 35ms

Hide
Type `unset STORE_DIR; STORE_DIR=$(mktemp -d /tmp/beholder-store.XXXXXX) && cd "$STORE_DIR" || { [ -z "${STORE_DIR:-}" ] || rm -rf "$STORE_DIR"; exit 1; }`
Enter
Type `git init -q && git config user.name 'Demo Author' && git config user.email 'demo@example.com'`
Enter
Type `mkdir -p src`
Enter
Type `printf 'pub fn clamp(v: i32, l: i32) -> i32 { if v > l { l } else { v } }\n' > src/lib.rs`
Enter
Type `git add src/lib.rs && git commit -q -m 'Initial implementation'`
Enter
Type `clear`
Enter
Wait
Sleep 300ms
Show

Type "beholder index --store --use-store"
Enter
Wait
Sleep 1s

Type "beholder store"
Enter
Wait
Sleep 1.5s

Type "beholder index --use-store"
Enter
Wait
Sleep 2s

Hide
Type `rm -rf "$STORE_DIR"`
Enter
Wait
