Require beholder
Require git

Set Shell "bash"
Set FontSize 16
Set Width 1040
Set Height 420
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 1ms

Hide
Type `unset GA_DIR; GA_DIR=$(mktemp -d /tmp/beholder-ga.XXXXXX) && cd "$GA_DIR" || { [ -z "${GA_DIR:-}" ] || rm -rf "$GA_DIR"; exit 1; }`
Enter
Type `git init -q && git config user.name 'Demo Author' && git config user.email 'demo@example.com'`
Enter
Type `mkdir -p src`
Enter
Type `cat <<'EOF' > src/lib.rs`
Enter
Type `pub fn clamp(value: i32, limit: i32) -> i32 {`
Enter
Type `    if value > limit { limit } else { value }`
Enter
Type `}`
Enter
Type ``
Enter
Type `pub fn score(value: i32) -> i32 {`
Enter
Type `    clamp(value, 100)`
Enter
Type `}`
Enter
Type `EOF`
Enter
Type `git add src/lib.rs && git commit -q -m 'Initial implementation'`
Enter
Type `cat <<'EOF' > src/lib.rs`
Enter
Type `pub fn clamp(value: i32, limit: i32) -> i32 {`
Enter
Type `    if limit <= 0 {`
Enter
Type `        return 0;`
Enter
Type `    }`
Enter
Type `    if value < 0 {`
Enter
Type `        if value < -limit {`
Enter
Type `            return -limit;`
Enter
Type `        }`
Enter
Type `        return value;`
Enter
Type `    }`
Enter
Type `    if value > limit { limit } else { value }`
Enter
Type `}`
Enter
Type ``
Enter
Type `pub fn score(value: i32) -> i32 {`
Enter
Type `    clamp(value, 100)`
Enter
Type `}`
Enter
Type `EOF`
Enter
Type `git add src/lib.rs && git commit -q -m 'Handle negative bounds in clamp'`
Enter
Type `clear`
Enter
Sleep 400ms
Show

Type "beholder report HEAD~1 HEAD --format markdown --threshold 0"
Enter
Sleep 1.5s
Screenshot docs/user/assets/github-action.png

Hide
Type `rm -rf "$GA_DIR"`
Enter
