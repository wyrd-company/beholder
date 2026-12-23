# Keep targets for units this release carries. A prerelease or 0.x release of
# the Action's unit has no floating major tag, even if another unit has a
# stable 1.0+ version.
def release_targets($units):
  INDEX($units[]; .id) as $by_id
  | .targets
  | with_entries(
      $by_id[.value.release_unit] as $unit
      | select($unit != null)
      | if .value.kind == "github-action-major-tag" then
          select(($unit.version | split("+")[0] | contains("-") | not) and (($unit.version | split(".")[0] | tonumber) >= 1))
          | ($unit.tag | rindex($unit.version)) as $position
          | if $position == null then error("version tag does not contain the version: " + $unit.tag)
            else .value.consumer_path.tag = ($unit.tag[:$position] + ($unit.version | split(".")[0]))
            end
        else .
        end
    );
