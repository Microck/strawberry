"""Generate source-oracle vectors from pinned public C# source and .NET 8."""
import argparse
import hashlib
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

PLAYER_SHA = "7a8606d886c083b1f16932c919564a612e17d5c8418aec01421f877e9e92be5b"
CALC_SHA = "f04d0250d2d10f3bcf8661a9daf9c1e9259a0307c6590211215b5e8c7a56360e"
HEADER = "# strawberry-source-oracle-v1 horizontal NormalUpdate"

def checked(path, expected):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"{path.name} does not match the pinned public source")
    return data.decode("utf-8-sig")

PROGRAM = """using System;
using Oracle;

float[] speeds = { -300,-100,-90,-70,-54,-42,-19,-1,-0.0f,0,1,19,42,54,70,90,100,300,
    MathF.BitDecrement(90),MathF.BitIncrement(90),MathF.BitDecrement(-90),MathF.BitIncrement(-90),
    MathF.BitDecrement(70),MathF.BitIncrement(70),MathF.BitDecrement(42),MathF.BitIncrement(42) };
foreach (var dt in new[]{1f/60,0.0166667f})
foreach(var speed in speeds)
for(int input=-1;input<=1;input++)
for(uint flags=0;flags<32;flags++) {
  uint val=BitConverter.SingleToUInt32Bits(speed), time=BitConverter.SingleToUInt32Bits(dt);
  Console.WriteLine($"{val:x8}\\t{input}\\t{flags}\\t{time:x8}\\t{Horizontal.StepBits(val,input,flags,time):x8}");
}
"""

def generate(player, calc, dotnet):
    fields = ["MaxRun", "RunAccel", "RunReduce", "AirMult", "HoldingMaxRun",
              "DuckFriction", "SpacePhysicsMult"]
    constants = "\n".join(
        re.search(r"\b(?:public|private) const float " + field + r" = [^;]+;", player).group()
        for field in fields
    )
    logic = player.split("//Running and Friction", 1)[1].split("//Vertical", 1)[0].strip()
    for old, new in {
        "Ducking": "ducking", "Speed.X": "speed", "Engine.DeltaTime": "delta",
        "level.CoreMode == Session.CoreModes.Cold": "cold", "Holding == null": "!holding",
        "level.InSpace": "inSpace", "Calc.Approach": "Approach",
    }.items():
        logic = logic.replace(old, new)
    approach = re.search(r"public static float Approach\(float val, float target, float maxMove\).*?\n\s*}", calc, re.S).group()
    with tempfile.TemporaryDirectory(prefix="strawberry-source-oracle-") as tmp:
        root = Path(tmp)
        (root / "Oracle.csproj").write_text(
            '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType>'
            '<TargetFramework>net8.0</TargetFramework><NuGetAudit>false</NuGetAudit>'
            '</PropertyGroup></Project>', encoding="utf-8",
        )
        (root / "Program.cs").write_text(PROGRAM, encoding="utf-8")
        (root / "Horizontal.cs").write_text(
            "using System;\nnamespace Oracle;\npublic static class Horizontal {\n"
            + constants + "\n" + approach + """
public static uint StepBits(uint speedBits, int moveX, uint flags, uint deltaBits) {
  float speed = BitConverter.UInt32BitsToSingle(speedBits), delta = BitConverter.UInt32BitsToSingle(deltaBits);
  bool onGround = (flags&1)!=0, ducking = (flags&2)!=0, cold = (flags&4)!=0, holding = (flags&8)!=0, inSpace = (flags&16)!=0;
""" + logic + "\nreturn BitConverter.SingleToUInt32Bits(speed);\n}\n}\n", encoding="utf-8",
        )
        env = dict(os.environ, DOTNET_CLI_TELEMETRY_OPTOUT="1", DOTNET_NOLOGO="1")
        subprocess.run([dotnet, "build", "--nologo", "-o", "out"], cwd=root,
                       env=env, stdout=sys.stderr, check=True, timeout=180)
        text = subprocess.check_output([dotnet, "out/Oracle.dll"], cwd=root,
                                       env=env, text=True, timeout=40)
    lines = text.splitlines()
    if len(lines) != 4992:
        raise ValueError("unexpected source-oracle row count")
    return lines

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    parser.add_argument("calc", type=Path)
    parser.add_argument("--dotnet", default="dotnet")
    parser.add_argument("--full", action="store_true")
    args = parser.parse_args()
    lines = generate(checked(args.player, PLAYER_SHA), checked(args.calc, CALC_SHA), args.dotnet)
    if not args.full:
        lines = [line for i, line in enumerate(lines) if (i // 96) % 26 in {0, 8, 18, 19}]
    print(HEADER)
    print("\n".join(lines))

if __name__ == "__main__":
    main()
