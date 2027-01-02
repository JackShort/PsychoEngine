# For scripts to read in: own_work_folder FOLDER_OF_SCRIPTS
# Gives this shell and all that it starts a folder of their own for temporary files, beside the compilers in ~/.blood.
# The system may clear its own while a test still runs, as Windows does when the disk is short. Within a run that has
# one already nothing changes. The folder goes when this shell ends, however it ends, see work_folder.py. What the
# scripts of games were compiled to stays for the next run, in a folder for each compiler.
own_work_folder() {
  [ -z "${_PE_WORK_FOLDER:-}" ] || return 0
  work_pid=$$
  # Windows has numbers of its own for its programs.
  if [ -r /proc/self/winpid ]; then read -r work_pid < /proc/self/winpid; fi
  # Short, since a Unix socket has room for about 100 characters and a path on Windows for 260. Windows also keeps
  # what an app from its store writes to the folder for caches in a far longer one of that app.
  work_folder=$HOME/.blood/tmp/$work_pid
  mkdir -p "$HOME/.blood/tmp"
  # One that is there belongs to an older run that had the same number, and is about to go.
  while [ -e "$work_folder" ]; do work_folder=${work_folder}_; done
  (umask 077 && mkdir "$work_folder")
  # Nobody's child, so that it outlives a run that is ended with all that it started.
  (python3 -B "$1/work_folder.py" "$work_pid" "$work_folder" >/dev/null 2>&1 </dev/null &)
  if command -v cygpath >/dev/null 2>&1; then work_folder=$(cygpath -w "$work_folder"); fi
  work_scripts=$HOME/.blood/scripts/$(sed -n 's/^name=\([^[:cntrl:]]*\).*/\1/p' "$1/venom.pin")
  mkdir -p "$work_scripts"
  touch "$work_scripts"
  export PE_SCRIPT_CACHE="${PE_SCRIPT_CACHE:-$work_scripts}" PE_SCRIPT_TEST_CACHE="${PE_SCRIPT_TEST_CACHE:-$work_scripts}"
  export _PE_WORK_FOLDER="$work_folder" TMPDIR="$work_folder" TEMP="$work_folder" TMP="$work_folder"
}
