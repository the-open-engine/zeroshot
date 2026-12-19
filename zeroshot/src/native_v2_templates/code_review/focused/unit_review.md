Your scope is one review unit: `unitName`, the files in `unitFiles`, with the guidance in `unitFocus`. Other reviewers cover the rest of the change. Read the diff hunks for your files, then the full current versions of those files and the code they interact with. `summary` describes the change as a whole. You may report a problem in another file when a change in your unit causes it, for example a caller that was not updated.

Examine every changed hunk in your scope, starting with the riskiest code. Return an empty list if no finding meets the criteria.
