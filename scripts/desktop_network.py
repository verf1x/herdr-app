"""Check the addressed socket calls recorded by scripts/test-desktop-network."""
import re
import sys


def check(lines):
    local = 0
    for number, line in enumerate(lines, 1):
        for family in re.findall(rb"\bsa_family=(AF_INET6|AF_INET|AF_UNIX)\b", line):
            if family != b"AF_UNIX":
                raise ValueError(f"{family.decode()} attempt on trace line {number}")
            local += 1
    if not local:
        raise ValueError("No AF_UNIX calls in startup trace")
    return local


if __name__ == "__main__":
    try:
        count = check(sys.stdin.buffer)
    except ValueError as error:
        sys.exit(str(error))
    print(f"DESK-1: AF_UNIX={count} AF_INET=0 AF_INET6=0")
