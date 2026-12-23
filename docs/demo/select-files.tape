Output docs/user/assets/select-files.gif

Require beholder
Require git

Set Shell "bash"
Set FontSize 16
Set Width 1040
Set Height 420
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 35ms

Hide
Type `unset SEL_DIR OUT_DIR; SEL_DIR=$(mktemp -d /tmp/beholder-select.XXXXXX) && OUT_DIR=$(mktemp -d /tmp/beholder-select-out.XXXXXX) && cd "$SEL_DIR" || { [ -z "${SEL_DIR:-}" ] || rm -rf "$SEL_DIR"; [ -z "${OUT_DIR:-}" ] || rm -rf "$OUT_DIR"; exit 1; }`
Enter
Type `git init -q && git config user.name 'Demo Author' && git config user.email 'demo@example.com'`
Enter
Type `mkdir -p src/lib generated`
Enter
Type `printf 'pub fn core(x: i32) -> i32 { x + 1 }\n' > src/lib/mod.rs`
Enter
Type `printf 'pub fn gen(x: i32) -> i32 { x * 2 }\n' > generated/auto.rs`
Enter
Type `git add . && git commit -q -m 'Initial files'`
Enter
Type `clear`
Enter
Wait
Sleep 300ms
Show

Type `beholder index --only src/lib --out-dir "$OUT_DIR/selected"`
Enter
Wait
Sleep 900ms

Type `cat "$OUT_DIR/selected/files.jsonl"`
Enter
Wait
Sleep 1.5s

Type `printf 'ignored_paths = ["generated/"]\n' > beholder.toml`
Enter
Wait
Sleep 500ms

Type `beholder index --out-dir "$OUT_DIR/filtered"`
Enter
Wait
Sleep 900ms

Type `cat "$OUT_DIR/filtered/files.jsonl"`
Enter
Wait
Sleep 2s

Hide
Type `rm -rf "$SEL_DIR" "$OUT_DIR"`
Enter
Wait
