# clapshim

A native front end for installed Python command line tools (Typer, Click, Cleo, Cappa, Cyclopts,
argparse): `--help`, argument errors and shell completions without starting Python.

=== "uv"

    ```bash
    uv tool install clapshim   # not `uvx`: wrapped commands link to the installed program
    ```

=== "pip"

    ```bash
    pip install clapshim   # Python 3.14+
    ```

=== "Cargo"

    ```bash
    cargo install clapshim   # needs uv on the PATH, or clinspector next to the wrapped CLI
    ```

```bash
clapshim wrap mknodes     # any installed Python CLI
mknodes --help            # answered by clapshim
clapshim unwrap mknodes   # back to the original script
```

[Usage](usage.md) shows the workflow and what happens on a call, [Commands](commands.md) lists every
command and option.

## Why?

--8<-- "README.md:why"
