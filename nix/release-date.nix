# The day `version` was released, as Unix seconds, from its heading in the
# changelog (`## 0.72.1 — 2026-12-29`); null without one.
{
  lib,
  changelog,
  version,
}:
let
  prefix = "## ${version} — ";
  heading = lib.findFirst (lib.hasPrefix prefix) null (lib.splitString "\n" changelog);
  date =
    if heading == null then
      null
    else
      builtins.match "([0-9]{4})-([0-9]{2})-([0-9]{2})" (
        lib.trim (lib.removePrefix prefix heading)
      );
  part = index: lib.toIntBase10 (builtins.elemAt date index);
  # Days since 1970-01-01, counting years from March so that a leap day is a
  # year's last.
  month = part 1;
  year = part 0 - (if month <= 2 then 1 else 0);
  dayOfYear = (153 * (month + (if month > 2 then -3 else 9)) + 2) / 5 + part 2 - 1;
  days = 365 * year + year / 4 - year / 100 + year / 400 + dayOfYear - 719468;
in
if date == null then null else days * 86400
