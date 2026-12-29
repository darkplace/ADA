"""PE/RT_MANIFEST parser shared by ada-package.sh and ada-install.sh.

Standard library only. Walks the PE resource table (IMAGE_RESOURCE_DIRECTORY)
to extract RT_MANIFEST resources (type 24), validates the XML with ElementTree
and checks the requestedExecutionLevel policy without regex or external tools.
"""

import xml.etree.ElementTree as ET


def _invalid(message):
    raise ValueError(message)


def pe_resource_manifests(data, label):
    """Walks the PE resource table and returns the RT_MANIFEST blobs (id 24)."""
    if len(data) < 64 or data[:2] != b"MZ":
        _invalid(f"{label} is not a Windows executable")
    pe_offset = int.from_bytes(data[0x3C:0x40], "little")
    if pe_offset + 24 > len(data) or data[pe_offset:pe_offset + 4] != b"PE\x00\x00":
        _invalid(f"{label} has an MZ header without a PE signature")
    coff = pe_offset + 4
    num_sections = int.from_bytes(data[coff + 2:coff + 4], "little")
    option_size = int.from_bytes(data[coff + 16:coff + 18], "little")
    option = coff + 20
    if option_size < 2 or option + option_size > len(data):
        _invalid(f"{label}: truncated PE optional header")
    magic = int.from_bytes(data[option:option + 2], "little")
    if magic == 0x10B:
        directories = option + 96
        number_dirs_offset = option + 92
    elif magic == 0x20B:
        directories = option + 112
        number_dirs_offset = option + 108
    else:
        _invalid(f"{label}: unknown PE format (magic 0x{magic:x})")
    if number_dirs_offset + 4 > option + option_size:
        _invalid(f"{label}: truncated PE optional header")
    number_dirs = int.from_bytes(data[number_dirs_offset:number_dirs_offset + 4], "little")
    if number_dirs <= 2 or directories + 24 > option + option_size:
        return []
    resource_rva = int.from_bytes(data[directories + 16:directories + 20], "little")
    resource_size = int.from_bytes(data[directories + 20:directories + 24], "little")
    if resource_rva == 0 or resource_size == 0:
        return []
    sections = []
    section_table = option + option_size
    for index in range(num_sections):
        offset = section_table + index * 40
        if offset + 40 > len(data):
            _invalid(f"{label}: truncated PE section table")
        virtual_size = int.from_bytes(data[offset + 8:offset + 12], "little")
        virtual_rva = int.from_bytes(data[offset + 12:offset + 16], "little")
        raw_size = int.from_bytes(data[offset + 16:offset + 20], "little")
        raw_offset = int.from_bytes(data[offset + 20:offset + 24], "little")
        sections.append((virtual_rva, max(virtual_size, raw_size), raw_size, raw_offset))

    def rva_to_offset(rva):
        for section_rva, span, raw_size, raw_offset in sections:
            if section_rva <= rva < section_rva + span:
                delta = rva - section_rva
                if delta < raw_size:
                    return raw_offset + delta
        return None

    root = rva_to_offset(resource_rva)
    if root is None:
        _invalid(f"{label}: could not map the PE resource table")
    manifests = []

    def walk(directory_offset, depth):
        if depth > 6 or directory_offset < 0 or directory_offset + 16 > len(data):
            _invalid(f"{label}: malformed PE resource table")
        named = int.from_bytes(data[directory_offset + 12:directory_offset + 14], "little")
        ids = int.from_bytes(data[directory_offset + 14:directory_offset + 16], "little")
        total = named + ids
        entries = directory_offset + 16
        if entries + total * 8 > len(data):
            _invalid(f"{label}: truncated PE resource entries")
        for index in range(total):
            entry = entries + index * 8
            name_field = int.from_bytes(data[entry:entry + 4], "little")
            offset_field = int.from_bytes(data[entry + 4:entry + 8], "little")
            if depth == 0 and (name_field & 0x80000000 or name_field != 24):
                continue
            target = root + (offset_field & 0x7FFFFFFF)
            if offset_field & 0x80000000:
                walk(target, depth + 1)
            elif depth >= 1:
                if target + 16 > len(data):
                    _invalid(f"{label}: truncated PE resource data entry")
                data_rva = int.from_bytes(data[target:target + 4], "little")
                data_size = int.from_bytes(data[target + 4:target + 8], "little")
                if data_size == 0:
                    continue
                data_offset = rva_to_offset(data_rva)
                if data_offset is None or data_offset + data_size > len(data):
                    _invalid(f"{label}: PE resource data outside the file")
                manifests.append(data[data_offset:data_offset + data_size])

    walk(root, 0)
    return manifests


def _local_name(tag):
    if not isinstance(tag, str):
        return ""
    return tag.rsplit("}", 1)[-1]


def _requested_execution_levels(blob, label):
    try:
        root = ET.fromstring(blob)
    except ET.ParseError as error:
        _invalid(f"{label}: RT_MANIFEST is not valid XML: {error}")
    return [
        element
        for element in root.iter()
        if _local_name(element.tag) == "requestedExecutionLevel"
    ]


def _describe_levels(levels):
    return [
        (element.attrib.get("level"), element.attrib.get("uiAccess"))
        for element in levels
    ]


def check_manifest_bytes(data, label, role):
    """Validates the RT_MANIFEST of ADA.exe (role='runner') or of a helper."""
    manifests = pe_resource_manifests(data, label)
    if len(manifests) > 1:
        _invalid(
            f"{label}: contains {len(manifests)} RT_MANIFEST resources in the same PE; "
            "at most one is required"
        )
    if role == "runner":
        if not manifests:
            _invalid(
                f"{label} embeds no RT_MANIFEST manifest with "
                'requestedExecutionLevel level="requireAdministrator" uiAccess="false"'
            )
        levels = _requested_execution_levels(manifests[0], label)
        if len(levels) != 1:
            _invalid(
                f"{label}: the RT_MANIFEST manifest must declare exactly one "
                f"requestedExecutionLevel (found: {len(levels)})"
            )
        level = levels[0].attrib.get("level")
        ui_access = levels[0].attrib.get("uiAccess")
        if level != "requireAdministrator" or ui_access != "false":
            _invalid(
                f"{label}: requestedExecutionLevel must be "
                'level="requireAdministrator" uiAccess="false" '
                f"(found: {_describe_levels(levels)!r})"
            )
        return
    if not manifests:
        return
    levels = _requested_execution_levels(manifests[0], label)
    if len(levels) > 1:
        _invalid(
            f"{label}: the helper RT_MANIFEST manifest declares more than one "
            f"requestedExecutionLevel ({_describe_levels(levels)!r}); "
            "only absence or asInvoker is allowed"
        )
    for element in levels:
        level = element.attrib.get("level")
        ui_access = element.attrib.get("uiAccess")
        if level in ("requireAdministrator", "highestAvailable"):
            _invalid(
                f"{label}: the helper must not request elevation "
                f"(requestedExecutionLevel level={level!r} uiAccess={ui_access!r})"
            )
        if ui_access == "true":
            _invalid(
                f"{label}: the helper must not declare uiAccess=\"true\" "
                f"(requestedExecutionLevel level={level!r} uiAccess={ui_access!r})"
            )
        if level != "asInvoker":
            _invalid(
                f"{label}: the helper may only declare absence of "
                f"requestedExecutionLevel or level=\"asInvoker\" "
                f"(found: {_describe_levels(levels)!r})"
            )
