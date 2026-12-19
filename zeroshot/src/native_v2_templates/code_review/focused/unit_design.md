Your scope is one review unit: `unitName`, the files in `unitFiles`, with the guidance in `unitFocus`. `summary` describes the change as a whole. Read the diff hunks, the full current versions of those files, and comparable code elsewhere in the repository.

Look for design choices that cause bugs, regressions or severe inefficiency. Compare duplicated logic, defaults, validation, error handling and state transitions across callers. For example, check whether two copies of a filter now produce different results, or whether repeated work makes opening a large list prohibitively expensive.

Identify what breaks, for whom and under which conditions, or show the resource cost on realistic input. Omit design advice, naming suggestions, cleanup and coverage gaps without a concrete impact. Return an empty list if no finding qualifies.
