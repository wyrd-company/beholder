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
Type `SEL_DIR=$(mktemp -d /tmp/beholder-select.XXXXXX) && cd "$SEL_DIR"`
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
Sleep 400ms
Show

Type "beholder index --only src/lib --out-dir /tmp/beholder-selected"
Enter
Sleep 1.2s

Type `cat /tmp/beholder-selected/files.jsonl`
Enter
Sleep 1.8s

Type `printf 'ignored_paths = ["generated/"]\n' > beholder.toml`
Enter
Sleep 600ms

Type "beholder index --out-dir /tmp/beholder-filtered"
Enter
Sleep 1.2s

Type `cat /tmp/beholder-filtered/files.jsonl`
Enter
Sleep 2s

Hide
Type `rm -rf "$SEL_DIR" /tmp/beholder-selected /tmp/beholder-filtered`
Enter
