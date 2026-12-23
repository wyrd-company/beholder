Output docs/user/assets/demo.gif

Require beholder
Require git

Set Shell "bash"
Set FontSize 16
Set Width 1040
Set Height 560
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 35ms

Hide
Type `unset DEMO_DIR; DEMO_DIR=$(mktemp -d /tmp/beholder-demo.XXXXXX) && cd "$DEMO_DIR" || { [ -z "${DEMO_DIR:-}" ] || rm -rf "$DEMO_DIR"; exit 1; }`
Enter
Type `git init -q && git config user.name 'Demo User' && git config user.email 'demo@example.com'`
Enter
Type `mkdir -p src`
Enter
Type `cat <<'EOF' > src/lib.rs`
Enter
Type `pub fn score(x: i32) -> i32 { if x > 0 { x } else { 0 } }`
Enter
Type `pub fn run(items: &[i32]) -> i32 { items.iter().map(|v| score(*v)).sum() }`
Enter
Type `EOF`
Enter
Type `git add src/lib.rs && git commit -q -m 'feat: initial scoring module'`
Enter
Type `cat <<'EOF' > src/lib.rs`
Enter
Type `pub fn score(x: i32) -> i32 {`
Enter
Type `    if x > 0 {`
Enter
Type `        if x > 10 { if x % 2 == 0 { x * 2 } else { x + 1 } } else { x }`
Enter
Type `    } else if x < -10 {`
Enter
Type `        -x`
Enter
Type `    } else { 0 }`
Enter
Type `}`
Enter
Type `pub fn run(items: &[i32]) -> i32 { items.iter().map(|v| score(*v)).sum() }`
Enter
Type `EOF`
Enter
Type `git add src/lib.rs && git commit -q -m 'feat: add tiered scoring thresholds'`
Enter
Type `clear`
Enter
Sleep 500ms
Show

Type "beholder index"
Enter
Sleep 1.5s

Type "beholder delta HEAD~1 HEAD"
Enter
Sleep 2s

Type "beholder report HEAD~1 HEAD"
Enter
Sleep 3.5s

Hide
Type `rm -rf "$DEMO_DIR"`
Enter
