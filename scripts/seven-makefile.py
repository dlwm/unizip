"""Add the UniZip adapter to a private build copy of 7-Zip."""
import pathlib
import shutil
import sys

source = pathlib.Path(sys.argv[1])
bridge = pathlib.Path(__file__).resolve().parent.parent / "native"
directory = source / "CPP/7zip/Bundles/Format7zF"
if sys.platform == "win32":
    shutil.copy2(bridge / "seven_bridge.cpp", directory / "UnizipBridge.cpp")
    shutil.copy2(bridge / "seven_bridge.h", directory)
    makefile = (directory / "makefile").read_text()
    anchor = '!include "../../7zip.mak"'
    replacement = 'CURRENT_OBJS = $O\\UnizipBridge.obj\nCFLAGS = $(CFLAGS) -I../../../..\n\n' + anchor
    if makefile.count(anchor) != 1:
        raise SystemExit("Unexpected upstream Windows makefile")
    (directory / "unizip.mak").write_text(makefile.replace(anchor, replacement))
else:
    makefile = (directory / "makefile.gcc").read_text()
    anchor = "include ../../7zip_gcc.mak"
    replacement = """OBJS += $O/UnizipBridge.o

include ../../7zip_gcc.mak

$O/UnizipBridge.o: $(UNIZIP_BRIDGE)/seven_bridge.cpp $(UNIZIP_BRIDGE)/seven_bridge.h
	$(CXX) $(CXXFLAGS) -I../../../.. -c "$<"
"""
    if makefile.count(anchor) != 1:
        raise SystemExit("Unexpected upstream GNU makefile")
    (directory / "unizip.gcc").write_text(makefile.replace(anchor, replacement))
