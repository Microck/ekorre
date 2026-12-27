# Stands for the installer of a release in the tests of the daemon. $1 is a file to leave a mark in.
echo "installed 9.10.2" > "$1"
echo "no room for the update"
exit 1
