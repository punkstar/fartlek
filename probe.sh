r() { echo "\$ $*"; perl -e 'alarm 15; exec @ARGV' "$@" 2>&1; echo "[exit $?]"; }
swiftc -suppress-warnings -o A k.swift; swiftc -suppress-warnings -o B k2.swift
security default-keychain; security list-keychains; echo "HOME=$HOME"
export QUIET=1
r ./A get; r ./A set one; r ./A get; r ./A set two; r ./A get
echo "== rebuilt program"; r ./B get; r ./B set three; r ./B delete; r ./A get
echo "== signed the same way, new content"; cp B C; r ./C get
r ./A set four
echo "== HOME elsewhere"; T=$(mktemp -d)
r env HOME=$T security default-keychain; r env HOME=$T security list-keychains
r env HOME=$T ./A get; r env HOME=$T ./A set five; r env HOME=$T ./A delete; r ./A get; find $T
echo "== root"; r sudo -E ./A get; r sudo ./A get
echo "== own keychain in HOME elsewhere"; mkdir -p $T/Library/Keychains $T/Library/Preferences
r env HOME=$T security create-keychain -p x login.keychain; r env HOME=$T security default-keychain -s login.keychain; r env HOME=$T security unlock-keychain -p x login.keychain
r env HOME=$T security default-keychain; r env HOME=$T ./A get; r env HOME=$T ./A set six; r env HOME=$T ./A get
r env HOME=$T security lock-keychain login.keychain; r env HOME=$T ./A get; r env HOME=$T ./A set seven; r env HOME=$T ./A delete
r security default-keychain; r security list-keychains; r ./A get
echo "== locked"; security lock-keychain; r ./A get; r ./A delete
