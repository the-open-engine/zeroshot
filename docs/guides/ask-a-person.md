---
description: 'Ask a person, find pending requests and continue a graph with a validated answer or deadline outcome.'
---

# Ask a person

A request pauses its branch until someone answers or the deadline passes. Other parallel
branches and active map items continue. A host can keep the run active for a while after
each question so a quick answer continues on the same machine. This doesn't change the deadline.
Check the inbox for new questions even when the run is still running.

When every remaining branch is waiting and the host no longer needs to keep the run active,
the controller saves progress and suspends. An answer then continues the run on its retained
workspace.

Keep using the original run ID. Use `--request-id` to address a particular question, including
parallel questions and repeated instances of one map node. Retry an answer with the same run ID,
request ID and payload to recover its original receipt without accepting it twice. Named request
detail retains the exact accepted answer and its readable answerer after the run finishes.

```sh
zeroshot inbox list
zeroshot inbox show RUN_ID --request-id REQUEST_ID
zeroshot answer RUN_ID --request-id REQUEST_ID --input answer.json
```

This graph asks for approval after each worker pass; a failed worker pass ends the run as
`worker_failed` without asking. Rejection sends feedback to the next pass; approval ends
successfully. The graph routes the request's existing `timeout` error to a failure.
The example is an ordinary custom graph; there is no built-in approval template.

```json title="graph.json"
{
  "profile": "openengine.graph.full/v1",
  "initialInput": {
    "kind": "record",
    "fields": {
      "task": {
        "required": true,
        "type": {
          "kind": "string"
        }
      },
      "text": {
        "required": true,
        "type": {
          "kind": "string"
        }
      },
      "feedback": {
        "required": true,
        "type": {
          "kind": "string"
        }
      }
    }
  },
  "policy": {
    "policy": "policy.native-v2@1",
    "default": "deny"
  },
  "root": {
    "kind": "seq",
    "name": "root",
    "state": {
      "kind": "record",
      "fields": {
        "task": {
          "required": true,
          "type": {
            "kind": "string"
          }
        },
        "text": {
          "required": true,
          "type": {
            "kind": "string"
          }
        },
        "feedback": {
          "required": true,
          "type": {
            "kind": "string"
          }
        }
      }
    },
    "children": [
      {
        "kind": "loop",
        "name": "review",
        "state": {
          "kind": "record",
          "fields": {
            "task": {
              "required": true,
              "type": {
                "kind": "string"
              }
            },
            "text": {
              "required": true,
              "type": {
                "kind": "string"
              }
            },
            "feedback": {
              "required": true,
              "type": {
                "kind": "string"
              }
            }
          }
        },
        "body": {
          "kind": "seq",
          "name": "round",
          "state": {
            "kind": "record",
            "fields": {
              "task": {
                "required": true,
                "type": {
                  "kind": "string"
                }
              },
              "text": {
                "required": true,
                "type": {
                  "kind": "string"
                }
              },
              "feedback": {
                "required": true,
                "type": {
                  "kind": "string"
                }
              }
            }
          },
          "children": [
            {
              "kind": "step",
              "name": "worker",
              "worker": "agent.worker@1",
              "instructions": "Implement the task in the shared repository. Address feedback on later passes and run focused checks. Return null.",
              "input": {
                "kind": "record",
                "fields": {
                  "task": {
                    "required": true,
                    "type": {
                      "kind": "string"
                    }
                  },
                  "feedback": {
                    "required": true,
                    "type": {
                      "kind": "string"
                    }
                  }
                }
              },
              "output": {
                "kind": "null"
              },
              "inputBindings": [
                {
                  "target": ["task"],
                  "value": {
                    "source": "state",
                    "path": ["task"]
                  }
                },
                {
                  "target": ["feedback"],
                  "value": {
                    "source": "state",
                    "path": ["feedback"]
                  }
                }
              ],
              "writeBindings": [],
              "attempts": 1
            },
            {
              "kind": "choice",
              "name": "worker_result",
              "state": {
                "kind": "record",
                "fields": {
                  "task": {
                    "required": true,
                    "type": {
                      "kind": "string"
                    }
                  },
                  "text": {
                    "required": true,
                    "type": {
                      "kind": "string"
                    }
                  },
                  "feedback": {
                    "required": true,
                    "type": {
                      "kind": "string"
                    }
                  }
                }
              },
              "branches": [
                {
                  "when": {
                    "kind": "in",
                    "value": {
                      "name": "worker",
                      "source": "error",
                      "field": null
                    },
                    "labels": ["crash", "malformed", "refusal", "timeout"]
                  },
                  "node": {
                    "kind": "fail",
                    "name": "worker_failed",
                    "reason": "worker_failed"
                  }
                }
              ],
              "otherwise": {
                "kind": "verifier",
                "name": "approval",
                "worker": "builtin.request.ask@1",
                "input": {
                  "kind": "record",
                  "fields": {
                    "text": {
                      "required": true,
                      "type": {
                        "kind": "string"
                      }
                    }
                  }
                },
                "output": {
                  "kind": "record",
                  "fields": {
                    "feedback": {
                      "required": true,
                      "type": {
                        "kind": "string"
                      }
                    }
                  }
                },
                "signals": {
                  "decision": ["approved", "rejected"]
                },
                "diagnostic": {
                  "kind": "record",
                  "fields": {
                    "message": {
                      "required": true,
                      "type": {
                        "kind": "string"
                      }
                    }
                  }
                },
                "inputBindings": [
                  {
                    "target": ["text"],
                    "value": {
                      "source": "state",
                      "path": ["text"]
                    }
                  }
                ],
                "writeBindings": [
                  {
                    "value": {
                      "node": "approval",
                      "channel": "out",
                      "path": ["feedback"]
                    },
                    "target": ["feedback"]
                  }
                ],
                "attempts": 1
              },
              "promotedStatePaths": [["feedback"]]
            }
          ],
          "promotedStatePaths": [["feedback"]]
        },
        "until": {
          "kind": "any",
          "guards": [
            {
              "kind": "in",
              "value": {
                "name": "approval",
                "source": "signal",
                "field": "decision"
              },
              "labels": ["approved"]
            },
            {
              "kind": "in",
              "value": {
                "name": "approval",
                "source": "error",
                "field": null
              },
              "labels": ["timeout"]
            }
          ]
        },
        "maxIterations": 20,
        "promotedStatePaths": [["feedback"]]
      },
      {
        "kind": "choice",
        "name": "result",
        "state": {
          "kind": "record",
          "fields": {
            "task": {
              "required": true,
              "type": {
                "kind": "string"
              }
            },
            "text": {
              "required": true,
              "type": {
                "kind": "string"
              }
            },
            "feedback": {
              "required": true,
              "type": {
                "kind": "string"
              }
            }
          }
        },
        "branches": [
          {
            "when": {
              "kind": "in",
              "value": {
                "name": "approval",
                "source": "error",
                "field": null
              },
              "labels": ["timeout"]
            },
            "node": {
              "kind": "fail",
              "name": "expired",
              "reason": "approval_expired"
            }
          },
          {
            "when": {
              "kind": "in",
              "value": {
                "name": "approval",
                "source": "signal",
                "field": "decision"
              },
              "labels": ["approved"]
            },
            "node": {
              "kind": "succeed",
              "name": "approved",
              "output": {
                "kind": "null"
              },
              "bindings": []
            }
          }
        ],
        "otherwise": {
          "kind": "fail",
          "name": "unapproved",
          "reason": "approval_exhausted"
        },
        "promotedStatePaths": []
      }
    ],
    "promotedStatePaths": []
  }
}
```

```json title="runtime.json"
{
  "harness": "codex",
  "provider": "openai",
  "nodes": {
    "worker": {
      "kind": "agent",
      "model": "gpt-5.3-codex",
      "sessionScope": "execution",
      "connections": {}
    },
    "approval": {
      "kind": "request"
    }
  }
}
```

```json title="input.json"
{
  "task": "Handle empty search results.",
  "text": "Approve the change, or reject with feedback.",
  "feedback": ""
}
```

```json title="answer.json"
{
  "signals": {
    "decision": "rejected"
  },
  "output": {
    "feedback": "Handle the empty case."
  }
}
```

Validate the files, then start the graph in your repository:

```bash
zeroshot run --title "Handle empty search results" --graph graph.json --input input.json --runtime-config runtime.json --validate-only
zeroshot run --title "Handle empty search results" --graph graph.json --input input.json --runtime-config runtime.json
zeroshot inbox list --limit 50
zeroshot inbox show RUN_ID
zeroshot answer RUN_ID --input answer.json
```

For approval, change the answer's decision to `approved` and give empty feedback. An answer must
provide every declared signal and every required output field. Unknown fields, signals and labels
are refused as `invalid_request`, naming the path, without consuming the request. To answer the
question you inspected, pass its request ID to
`zeroshot answer RUN_ID --request-id REQUEST_ID --input answer.json`. The authority resolves that
request across handoffs. An identical retry returns the original success; a conflicting answer
fails without changing the accepted value or its author.

`zeroshot resume RUN_ID --restart` starts at the original graph entry with its admitted input.
It can repeat prerequisite work and issue a fresh question with a new request ID. The earlier
question's accepted receipt remains readable by its original request ID; it cannot answer the
fresh question. For continuation after a failure, use default resume when an eligible checkpoint
survives, or select an exact surviving checkpoint with `--from-checkpoint CHECKPOINT_ID`.
Recovery keeps the current working files unless `--discard-workspace-changes` is requested.
Generic hosted v2 recovery uses a retained `--operation-key` for identical retries after a lost
reply; see [Hosted recovery v2](../reference/target-runtime.md#hosted-run-wide-recovery-v2).

Every request has a deadline: `timeoutMs` from creation, 7 days when omitted, at most 30 days.
Acceptance is strictly before the deadline. At or after it, `answer` checks expiry before content,
records an `expiry` vector and exits 1. A suspended run continues and reports its original run ID.
A running branch handles its own timeout. The graph fails with `unhandled`
if no guard reads the request node's error selector. The example
routes `timeout` to an explicit failure. Local and direct targets have no request timer. Inbox reads
report overdue requests as `expired` without changing the suspended run or starting anything.

`inbox list` returns `requests` and optional `nextAfter` in run ID and request ID order. Pass that cursor with
`--after`; `--limit` accepts 1 through 100, default 50. Answered
and force-stopped requests drop from the list. `inbox show RUN_ID` shows the pending question when there is just one.
For concurrent or earlier questions, pass `--request-id REQUEST_ID`. Named detail retains the
issued question and its `answered`, `expired` or `stopped` disposition. Accepted answers include
`answer`, `answeredBy` and `answeredAt`; pending, expired and stopped requests omit them. Older
answers without identity evidence display “Answerer unknown.”
Older file answers may retain only a worker's hydrated path. When the original selection cannot be
reconstructed, detail and history omit `answer` and return `answerUnavailable: true` while retaining
the answered disposition and question. Such a receipt cannot establish equality for an answer retry.

Use `vectors RUN_ID` for bounded summaries and `vectors show RUN_ID ID` for full requests and
answers. Continuations extend the same ordered record. For a request inside a concurrent group,
`checkpoints` lists the group entry. A forward continuation preserves progress inside the group.
The run viewer shows questions and answers in order. Use the CLI or SDK to answer a pending question.

Request nodes use `builtin.request.ask@1` with `{"kind":"request"}`. They must be verifiers with
a record input containing required string `text`, a record output, the fixed message diagnostic, no
instructions and one attempt. Output fields can be scalar values, enums, nested records, arrays or
filepaths. They may appear in sequences, choices, loops, parallel branches and map items.
Request nodes in one graph may declare different signals and outputs. Each answer is checked
against the node that asked.
Declare additional typed input fields and bind them with ordinary `inputBindings` to show selected
state directly. For example, an `issues` array can hold each issue's complete `url`, `title`, `labels`
and `body`. The editor's **Inputs** section supports these connections. CLI `inbox show`, SDK
`detail.request.values` and the viewer's Steps and Graph cards expose those exact values.
Strings retain their whitespace and punctuation, including strings that look like JSON or Markdown.
Open the viewer's disclosures and page controls to read larger selections.

Selected values are copied into `RequestPrepared` before publication. Publication retries, restarts
and archived requests retain that snapshot, even if a later step edits the state. Older requests
without recorded selections have no `values`. Filepath selections display their path; only explicit
`artifacts` declarations publish downloadable files. The existing serialized input, ledger-event,
request-declaration and response limits still apply; oversized selections are refused in full.
Displaying a selection does not enforce downstream filing authorization; later steps follow their
authored bindings.
Workspace checkpoints must be enabled. Stack profiles cannot contain requests.
To pause until a time instead of a person, see [Wait until a time](wait.md).

Add `--target NAME` to `answer` and either inbox command for a named target. Discovery must advertise
`request_ask: {"kind":"openengine.request-ask/v1"}`. Answers use the same resume route and fresh
connection authorization as `resume`; `--forward-gh-token` has the same meaning. Hosted inbox
routes use the separate `hosted_inbox` extension (`openengine.hosted-inbox/v1`). A target without
those routes refuses inbox reads. Vector reads still require only `openengine.run-vectors/v1`.

The Python SDK exposes `Client.inbox(after, limit)`, `Run.request(request_id=...)` and `Run.answer(answer, request_id=...)`.
An addressed answer follows its original run and question IDs across recovery.
`detail.answer` preserves the accepted JSON and `detail.answered_by.display_name` names the winner.
If the run is still preparing after 30 seconds, retry with the same request ID and answer payload.
`RunStatus.request` carries the question. See the [Python SDK guide](python-sdk.md).
