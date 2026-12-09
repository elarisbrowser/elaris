#!/usr/bin/env python3
"""Generates what the pinned LibWeb binding generator leaves out: the interfaces exposed to a service worker's global
scope, and that global's mixin.

The pinned Ladybird has the `ServiceWorkerGlobalScope` interface but no exposure set for it (its generator stops at a
`TODO()`), so a service worker would have no `fetch`, `importScripts` or timers. Later upstream revisions add the set.
This script gets the same files from Ladybird's own generator modules, unmodified, and it is not needed once the pin
moves past that change.

It reads the IDL files the main generator read, from the dependency file that generator wrote, so the two always agree.
"""

import argparse
import re
import sys

from pathlib import Path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--ladybird-source", required=True, type=Path)
    parser.add_argument("--depfile", required=True, type=Path, help="The main generator's dependency file")
    parser.add_argument("-o", "--output-path", required=True, type=Path)
    arguments = parser.parse_args()

    sys.path.append(str(arguments.ladybird_source / "Meta"))

    from Generators.generate_libweb_bindings import write_generated_file
    from Generators.generate_libweb_bindings import write_global_mixin_idl_header
    from Generators.libweb_bindings.context import GenerationContext
    from Generators.libweb_bindings.intrinsics import collect_interface_sets
    from Generators.libweb_bindings.intrinsics import parse_exposure_set
    from Generators.libweb_bindings.intrinsics import write_exposed_interface_header
    from Generators.libweb_bindings.intrinsics import write_exposed_interface_implementation
    from Utils.webidl_parser import parse_module

    # The dependency file lists every input of the main generator; the IDL files among them are what it parsed.
    paths = [Path(token) for token in re.findall(r"\S+[.]idl", arguments.depfile.read_text(encoding="utf-8"))]
    modules = [parse_module(path, path.read_text(encoding="utf-8")) for path in dict.fromkeys(paths)]
    context = GenerationContext(modules)
    interface_sets = collect_interface_sets(context.modules)

    exposed = [
        interface
        for interface in interface_sets.intrinsics
        if "ServiceWorker" in parse_exposure_set(interface.name, interface.extended_attributes["Exposed"])
    ]
    global_scope = context.interfaces.get("ServiceWorkerGlobalScope")
    if global_scope is None:
        print("error: no ServiceWorkerGlobalScope interface", file=sys.stderr)
        return 1

    output = arguments.output_path
    output.mkdir(parents=True, exist_ok=True)
    write_generated_file(output / "ServiceWorkerExposedInterfaces.h", write_exposed_interface_header, "ServiceWorker")
    write_generated_file(
        output / "ServiceWorkerExposedInterfaces.cpp", write_exposed_interface_implementation, "ServiceWorker", exposed
    )
    write_generated_file(
        output / "ServiceWorkerGlobalScopeGlobalMixin.h", write_global_mixin_idl_header, global_scope, context
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
