# Source this file in the Bash shell that owns the Hive reader session.
hive_bind_reader() {
    unset hive_reader_binding
    if [[ $# != 7 || $1 != /* || $2 != /* || $7 != /* || -z $3 || -z $4 || -z $5 || -z $6 ]]; then
        printf '%s\n' 'Usage: hive_bind_reader ABS_HIVE ABS_WORKSPACE UUID DATABASE PORT READER_USER ABS_PASSWORD_FILE' >&2
        return 2
    fi
    hive_reader_binding=("$@")
}

hive_read() (
    set +x
    case "${1-} ${2-}" in
        'workspace status'|'workspace doctor'|'context resolve'|'task show'|'task ready'|'task blocked'|'operation show') ;;
        *)
            printf '%s\n' 'Choose a supported Hive inspection command.' >&2
            return 2
            ;;
    esac
    if [[ ! -v 'hive_reader_binding[6]' ]]; then
        printf '%s\n' 'Bind the current launch reader with hive_bind_reader first.' >&2
        return 2
    fi
    local group=$1 action=$2 arg password
    local -a workspace=()
    if [[ $group != task ]]; then
        workspace=(--workspace "${hive_reader_binding[1]}")
    fi
    shift 2
    for arg in "$@"; do
        case "$arg" in
            --workspace|--workspace=*|--workspace-id|--workspace-id=*|--database|--database=*|--port|--port=*|--format|--format=*)
                printf '%s\n' 'Rebind the reader to change the workspace or endpoint.' >&2
                return 2
                ;;
        esac
    done
    password=$(<"${hive_reader_binding[6]}") || return
    if [[ -z $password ]]; then
        printf '%s\n' 'The current launch reader password file is empty.' >&2
        return 2
    fi
    HIVE_DOLT_USER=${hive_reader_binding[5]} HIVE_DOLT_PASSWORD=$password \
        "${hive_reader_binding[0]}" --json "$group" "$action" \
        "${workspace[@]}" --workspace-id "${hive_reader_binding[2]}" \
        --database "${hive_reader_binding[3]}" --port "${hive_reader_binding[4]}" "$@"
)
