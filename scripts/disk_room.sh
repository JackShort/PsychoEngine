# For scripts to read in: with_disk_room FOLDER_OF_SCRIPTS COMMAND...
# Hands this shell over to COMMAND, with a watch beside it that ends it with a plain message when the disk is nearly
# full. Call it in a subshell, or last. The watch ends by itself, see disk_room.py.
with_disk_room() {
  disk_room=$1/disk_room.py
  shift
  disk_room_pid=
  # Windows has numbers of its own for its programs.
  if [ -r /proc/self/winpid ]; then read -r disk_room_pid < /proc/self/winpid; fi
  # shellcheck disable=SC2086
  python3 -B "$disk_room" $disk_room_pid >/dev/null </dev/null &
  exec "$@"
}
