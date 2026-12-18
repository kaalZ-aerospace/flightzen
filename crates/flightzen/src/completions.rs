//! `flightzen completions <shell>`: prints a completion script for bash, zsh,
//! fish or powershell. Static text — no extra crates — so the CLI keeps its
//! single optional dependency (calamine).

const BASH: &str = r#"# bash completion for flightzen(1). Install with:
#   flightzen completions bash > ~/.local/share/bash-completion/completions/flightzen
# or: sudo flightzen completions bash > /etc/bash_completion.d/flightzen
_flightzen() {
    local cur prev cmd
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    cmd="${COMP_WORDS[1]}"

    if ((COMP_CWORD == 1)); then
        COMPREPLY=($(compgen -W "init lint decode verify sim import explain diff fmt gen book keygen sign completions rules --help --version" -- "$cur"))
        return
    fi

    case "$prev" in
        --dict|-d|--input|-i|--mission|--version|--define|--packet|--command|--cuc|--epoch|--sheet|--golden|--seed|--count|-n|--vcid|--key)
            COMPREPLY=($(compgen -f -- "$cur")); return ;;
        -o|--output)
            COMPREPLY=($(compgen -f -- "$cur")); return ;;
        --format)
            case "$cmd" in
                lint|diff) COMPREPLY=($(compgen -W "text json github gitlab" -- "$cur")) ;;
                decode)    COMPREPLY=($(compgen -W "jsonl csv" -- "$cur")) ;;
                explain)   COMPREPLY=($(compgen -W "text json" -- "$cur")) ;;
            esac
            return ;;
        --endianness) COMPREPLY=($(compgen -W "big little" -- "$cur")); return ;;
        --target|-t)  COMPREPLY=($(compgen -W "c python xtce xtce13" -- "$cur")); return ;;
    esac

    if [[ "$cur" == -* ]]; then
        case "$cmd" in
            init)        COMPREPLY=($(compgen -W "--name --version --endianness --spacecraft-id --packet --command --force -o --output" -- "$cur")) ;;
            lint)        COMPREPLY=($(compgen -W "--format --deny-warnings" -- "$cur")) ;;
            decode)      COMPREPLY=($(compgen -W "--dict --frames --binary --format --keep-idle --fail-on-anomaly" -- "$cur")) ;;
            verify)      COMPREPLY=($(compgen -W "--dict --frames --binary --keep-idle --golden --bless" -- "$cur")) ;;
            sim)         COMPREPLY=($(compgen -W "--dict --count --seed --frames --vcid --binary" -- "$cur")) ;;
            import)      COMPREPLY=($(compgen -W "--mission --version --define --packet --command --endianness --cuc --epoch --sheet -o --output" -- "$cur")) ;;
            explain)     COMPREPLY=($(compgen -W "--dict --input --binary --packets --frames --format" -- "$cur")) ;;
            diff)        COMPREPLY=($(compgen -W "--format --allow-breaking --no-version-check" -- "$cur")) ;;
            fmt)         COMPREPLY=($(compgen -W "--check --write" -- "$cur")) ;;
            gen)         COMPREPLY=($(compgen -W "--target -o --output" -- "$cur")) ;;
            book)        COMPREPLY=($(compgen -W "-o --output" -- "$cur")) ;;
            sign)        COMPREPLY=($(compgen -W "--key -o --output" -- "$cur")) ;;
            completions) COMPREPLY=($(compgen -W "bash zsh fish powershell" -- "$cur")) ;;
        esac
        return
    fi

    case "$cmd" in
        lint|diff|fmt|gen|book|explain|verify|sim|sign|init)
            COMPREPLY=($(compgen -f -X '!*.flightzen' -- "$cur")) ;;
        keygen)
            COMPREPLY=($(compgen -f -- "$cur")) ;;
        import)
            COMPREPLY=($(compgen -f -X '!*.@(csv|xlsx|xlsm|xls|ods|xml|json|h|hpp|hh|flightzen)' -- "$cur")) ;;
        completions)
            COMPREPLY=($(compgen -W "bash zsh fish powershell" -- "$cur")) ;;
    esac
}
complete -F _flightzen flightzen
"#;

const ZSH: &str = r#"#compdef flightzen
# zsh completion for flightzen(1). Install with:
#   flightzen completions zsh > "${fpath[1]}/_flightzen"
# (any directory in your $fpath works; then `compinit`)
_flightzen() {
    local -a cmds
    cmds=(init lint decode verify sim import explain diff fmt gen book keygen sign completions rules)

    if ((CURRENT == 2)); then
        _describe 'command' cmds
        _arguments '--help[show usage]' '--version[show version]'
        return
    fi

    local cmd="$words[2]"
    case "$words[CURRENT-1]" in
        --dict|-d|--input|-i|--mission|--version|--define|--packet|--command|--cuc|--epoch|--sheet|--golden|--seed|--count|-n|--vcid|--key|-o|--output)
            _files; return ;;
        --format)
            case "$cmd" in
                lint|diff) _values 'format' text json github gitlab ;;
                decode)    _values 'format' jsonl csv ;;
                explain)   _values 'format' text json ;;
            esac
            return ;;
        --endianness) _values 'endianness' big little; return ;;
        --target|-t)  _values 'target' c python xtce xtce13; return ;;
    esac

    case "$cmd" in
        init)    _arguments '--name[mission name]:' '--version[semver]:' '--endianness:endianness:(big little)' '--spacecraft-id[SCID]:' '*--packet[NAME=APID]:' '*--command[NAME=APID]:' '--force[overwrite]' '(-o --output)'{-o,--output}'[out file]:file:_files' '*:dictionary:_files -g "*.flightzen"' ;;
        lint)    _arguments '--format[output format]:format:(text json github gitlab)' '--deny-warnings[fail on warnings]' '*:dictionary:_files -g "*.flightzen"' ;;
        decode)  _arguments '--dict[dictionary file]:dictionary:_files -g "*.flightzen"' '--frames[TM frames]' '--binary[raw bytes]' '--format[output]:format:(jsonl csv)' '--keep-idle[keep idle packets]' '--fail-on-anomaly[exit 1 on anomalies]' '*:input:_files' ;;
        verify)  _arguments '--dict[dictionary file]:dictionary:_files -g "*.flightzen"' '--frames[TM frames]' '--binary[raw bytes]' '--keep-idle[keep idle packets]' '--golden[golden file]:golden:_files' '--bless[re-record the golden file]' '*:input:_files' ;;
        sim)     _arguments '--dict[dictionary file]:dictionary:_files -g "*.flightzen"' '--count[packets per definition]:count:' '--seed[deterministic seed]:seed:' '--frames[pack into TM frames]' '--vcid[virtual channel]:vcid:(0 1 2 3 4 5 6 7)' '--binary[raw bytes]' '*:packet/command:_files' ;;
        import)  _arguments '--mission[name]:' '--version[semver]:' '*--define[PKG/NAME=VALUE]:' '*--packet[STRUCT=APID]:' '*--command[STRUCT=APID]:' '--endianness:endianness:(big little)' '--cuc[coarse,fine]:' '--epoch[epoch]:' '--sheet[sheet]:' '(-o --output)'{-o,--output}'[out file]:file:_files' '*:ICD:_files' ;;
        explain) _arguments '--dict[dictionary file]:dictionary:_files -g "*.flightzen"' '--input[input file]:file:_files' '--binary[raw bytes]' '--packets[space packets]' '--frames[TM frames]' '--format[output]:format:(text json)' '*:hex:' ;;
        diff)    _arguments '--format[output]:format:(text json github gitlab)' '--allow-breaking[accept breaking changes]' '--no-version-check[skip bump check]' '1:old dictionary:_files -g "*.flightzen"' '2:new dictionary:_files -g "*.flightzen"' ;;
        fmt)     _arguments '--check[report only]' '--write[rewrite files]' '*:dictionary:_files -g "*.flightzen"' ;;
        gen)     _arguments '--target[code target]:target:(c python xtce xtce13)' '(-o --output)'{-o,--output}'[out file]:file:_files' '*:dictionary:_files -g "*.flightzen"' ;;
        book)    _arguments '(-o --output)'{-o,--output}'[out file]:file:_files' '*:dictionary:_files -g "*.flightzen"' ;;
        keygen)  _arguments '1:key file:_files' ;;
        sign)    _arguments '--key[sign with key file]:key file:_files' '(-o --output)'{-o,--output}'[out file]:file:_files' '1:dictionary:_files -g "*.flightzen"' ;;
        completions) _values 'shell' bash zsh fish powershell ;;
    esac
}
_flightzen "$@"
"#;

const FISH: &str = r#"# fish completion for flightzen(1). Install with:
#   flightzen completions fish > ~/.config/fish/completions/flightzen.fish
complete -c flightzen -f
complete -c flightzen -n '__fish_use_subcommand' -a 'init' -d 'Write a starter dictionary'
complete -c flightzen -n '__fish_use_subcommand' -a 'lint' -d 'Check dictionaries'
complete -c flightzen -n '__fish_use_subcommand' -a 'decode' -d 'Packets/frames to JSONL/CSV'
complete -c flightzen -n '__fish_use_subcommand' -a 'verify' -d 'Compare a capture with its golden decode'
complete -c flightzen -n '__fish_use_subcommand' -a 'sim' -d 'Generate synthetic packets'
complete -c flightzen -n '__fish_use_subcommand' -a 'import' -d 'ICD/XTCE/EDS/F Prime/C to .flightzen'
complete -c flightzen -n '__fish_use_subcommand' -a 'explain' -d 'Bit-by-bit hex breakdown'
complete -c flightzen -n '__fish_use_subcommand' -a 'diff' -d 'PATCH/MINOR/BREAKING between dictionaries'
complete -c flightzen -n '__fish_use_subcommand' -a 'fmt' -d 'Canonical form'
complete -c flightzen -n '__fish_use_subcommand' -a 'gen' -d 'Generate C/Python/XTCE'
complete -c flightzen -n '__fish_use_subcommand' -a 'book' -d 'Write the Markdown data book'
complete -c flightzen -n '__fish_use_subcommand' -a 'keygen' -d 'Write a signing key file'
complete -c flightzen -n '__fish_use_subcommand' -a 'sign' -d 'Sign or verify a dictionary'
complete -c flightzen -n '__fish_use_subcommand' -a 'completions' -d 'Print a completion script'
complete -c flightzen -n '__fish_use_subcommand' -a 'rules' -d 'List lint codes'
complete -c flightzen -l help -d 'Show usage'
complete -c flightzen -l version -d 'Show version'
complete -c flightzen -n '__fish_seen_subcommand_from init' -l name -r
complete -c flightzen -n '__fish_seen_subcommand_from init' -l version -r
complete -c flightzen -n '__fish_seen_subcommand_from init' -l endianness -a 'big little'
complete -c flightzen -n '__fish_seen_subcommand_from init' -l spacecraft-id -r
complete -c flightzen -n '__fish_seen_subcommand_from init' -l packet -r
complete -c flightzen -n '__fish_seen_subcommand_from init' -l command -r
complete -c flightzen -n '__fish_seen_subcommand_from init' -l force
complete -c flightzen -n '__fish_seen_subcommand_from init' -s o -l output -r -F
for cmd in lint diff
    complete -c flightzen -n "__fish_seen_subcommand_from $cmd" -l format -a 'text json github gitlab'
end
complete -c flightzen -n '__fish_seen_subcommand_from lint' -l deny-warnings
complete -c flightzen -n '__fish_seen_subcommand_from diff' -l allow-breaking
complete -c flightzen -n '__fish_seen_subcommand_from diff' -l no-version-check
complete -c flightzen -n '__fish_seen_subcommand_from decode' -l dict -r -F
complete -c flightzen -n '__fish_seen_subcommand_from decode' -l format -a 'jsonl csv'
complete -c flightzen -n '__fish_seen_subcommand_from decode' -l frames
complete -c flightzen -n '__fish_seen_subcommand_from decode' -l binary
complete -c flightzen -n '__fish_seen_subcommand_from decode' -l keep-idle
complete -c flightzen -n '__fish_seen_subcommand_from decode' -l fail-on-anomaly
complete -c flightzen -n '__fish_seen_subcommand_from verify' -l dict -r -F
complete -c flightzen -n '__fish_seen_subcommand_from verify' -l frames
complete -c flightzen -n '__fish_seen_subcommand_from verify' -l binary
complete -c flightzen -n '__fish_seen_subcommand_from verify' -l keep-idle
complete -c flightzen -n '__fish_seen_subcommand_from verify' -l golden -r -F
complete -c flightzen -n '__fish_seen_subcommand_from verify' -l bless
complete -c flightzen -n '__fish_seen_subcommand_from sim' -l dict -r -F
complete -c flightzen -n '__fish_seen_subcommand_from sim' -l count -r
complete -c flightzen -n '__fish_seen_subcommand_from sim' -l seed -r
complete -c flightzen -n '__fish_seen_subcommand_from sim' -l frames
complete -c flightzen -n '__fish_seen_subcommand_from sim' -l vcid -r
complete -c flightzen -n '__fish_seen_subcommand_from sim' -l binary
complete -c flightzen -n '__fish_seen_subcommand_from explain' -l dict -r -F
complete -c flightzen -n '__fish_seen_subcommand_from explain' -l input -r -F
complete -c flightzen -n '__fish_seen_subcommand_from explain' -l format -a 'text json'
complete -c flightzen -n '__fish_seen_subcommand_from explain' -l binary
complete -c flightzen -n '__fish_seen_subcommand_from explain' -l packets
complete -c flightzen -n '__fish_seen_subcommand_from explain' -l frames
complete -c flightzen -n '__fish_seen_subcommand_from import' -l mission -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l version -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l define -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l packet -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l command -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l endianness -a 'big little'
complete -c flightzen -n '__fish_seen_subcommand_from import' -l cuc -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l epoch -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -l sheet -r
complete -c flightzen -n '__fish_seen_subcommand_from import' -s o -l output -r -F
complete -c flightzen -n '__fish_seen_subcommand_from fmt' -l check
complete -c flightzen -n '__fish_seen_subcommand_from fmt' -l write
complete -c flightzen -n '__fish_seen_subcommand_from gen' -l target -a 'c python xtce xtce13'
complete -c flightzen -n '__fish_seen_subcommand_from gen' -s o -l output -r -F
complete -c flightzen -n '__fish_seen_subcommand_from book' -s o -l output -r -F
complete -c flightzen -n '__fish_seen_subcommand_from sign' -l key -r -F
complete -c flightzen -n '__fish_seen_subcommand_from sign' -s o -l output -r -F
complete -c flightzen -n '__fish_seen_subcommand_from keygen' -F
complete -c flightzen -n '__fish_seen_subcommand_from completions' -a 'bash zsh fish powershell'
complete -c flightzen -n '__fish_seen_subcommand_from lint diff fmt gen book sign init' -F -a '*.flightzen'
"#;

const POWERSHELL: &str = r#"# powershell completion for flightzen(1). Install by adding to $PROFILE:
#   flightzen completions powershell | Out-String | Invoke-Expression
Register-ArgumentCompleter -Native -CommandName flightzen -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $words = $commandAst.CommandElements | ForEach-Object { $_.ToString() }
    $commands = 'init','lint','decode','verify','sim','import','explain','diff','fmt','gen','book','keygen','sign','completions','rules'
    $opts = @{
        init    = '--name','--version','--endianness','--spacecraft-id','--packet','--command','--force','-o','--output'
        lint    = '--format','--deny-warnings'
        decode  = '--dict','--frames','--binary','--format','--keep-idle','--fail-on-anomaly'
        verify  = '--dict','--frames','--binary','--keep-idle','--golden','--bless'
        sim     = '--dict','--count','--seed','--frames','--vcid','--binary'
        import  = '--mission','--version','--define','--packet','--command','--endianness','--cuc','--epoch','--sheet','-o','--output'
        explain = '--dict','--input','--binary','--packets','--frames','--format'
        diff    = '--format','--allow-breaking','--no-version-check'
        fmt     = '--check','--write'
        gen     = '--target','-o','--output'
        book    = '-o','--output'
        keygen  = @()
        sign    = '--key','-o','--output'
        completions = 'bash','zsh','fish','powershell'
    }
    if ($words.Count -le 2) {
        $commands + '--help','--version' | Where-Object { $_ -like "$wordToComplete*" } |
            ForEach-Object { [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterName', $_) }
        return
    }
    $cmd = $words[1]
    $prev = $words[-2]
    switch ($prev) {
        '--format' {
            $v = switch ($cmd) { 'decode' { 'jsonl','csv' } 'explain' { 'text','json' } default { 'text','json','github','gitlab' } }
            $v | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object {
                [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) }
            return
        }
        '--endianness' { 'big','little' | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object { [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) }; return }
        { $_ -in '--target','-t' } { 'c','python','xtce','xtce13' | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object { [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) }; return }
    }
    if ($wordToComplete -like '-*') {
        $opts[$cmd] | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object {
            [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterName', $_) }
    }
}
"#;

/// The completion script for `shell`, or `None` if unknown.
pub fn script(shell: &str) -> Option<&'static str> {
    match shell {
        "bash" | "sh" => Some(BASH),
        "zsh" => Some(ZSH),
        "fish" => Some(FISH),
        "powershell" | "pwsh" | "ps1" => Some(POWERSHELL),
        _ => None,
    }
}
