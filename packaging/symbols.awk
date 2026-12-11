function replace_path(line, path, replacement,    result, offset) {
    while ((offset = index(line, path)) != 0) {
        result = result substr(line, 1, offset - 1) replacement
        line = substr(line, offset + length(path))
    }
    return result line
}

/^(STACK|INLINE)/ { next }
# C++ lambda names can contain absolute file names, including more than one per symbol.
{ print replace_path(replace_path($0, source, ""), home, "/build/") }
