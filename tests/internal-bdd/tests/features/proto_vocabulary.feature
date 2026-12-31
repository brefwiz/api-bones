# SPDX-License-Identifier: MIT
@library @proto
Feature: Proto vocabulary shipped to contract authors

  Contract authors compile against the proto files this crate ships. The
  vocabulary they declare there -- resources, call shapes, MCP opt-in, and
  the automation surface of triggers, actions, classifications and templates
  -- reads back exactly as declared, the retired MCP shape field stays
  refused, no generic dispatch kind exists, and the manifest a release signs
  carries the declared surface unchanged.

  Scenario: The shipped files include the field behavior vocabulary
    Then the shipped files include "google/api/field_behavior.proto"
    And the shipped files include "bones/v1/annotations.proto"
    And the shipped files include "bones/v1/automation_manifest.proto"
    And the shipped files include "bones/v1/stream.proto"
    And the shipped files include "bones/v1/subject_check.proto"

  Scenario: A resource declaration reads back its type, identity and method overrides
    Given a contract declaring a resource "reservation" identified by "id" with update "ReplaceReservation"
    When the contract is compiled against the shipped files
    Then the resource type is "reservation"
    And the resource identity field is "id"
    And the resource update method is "ReplaceReservation"

  Scenario: A resource without overrides leaves every method name empty
    Given a contract declaring a resource "bare" identified by "name" with no overrides
    When the contract is compiled against the shipped files
    Then the resource type is "bare"
    And the resource identity field is "name"
    And the resource declares no method names

  Scenario Outline: Every call shape reads back
    Given a contract declaring a method with call shape "<shape>"
    When the contract is compiled against the shipped files
    Then the method call shape is "<shape>"

    Examples:
      | shape                       |
      | CALL_SHAPE_UNARY            |
      | CALL_SHAPE_CLIENT_STREAM    |
      | CALL_SHAPE_FINITE_STREAM    |
      | CALL_SHAPE_UNBOUNDED_STREAM |
      | CALL_SHAPE_LONG_RUNNING     |

  Scenario: A batch method reads back the single-item method it batches
    Given a contract declaring a method that batches "DeriveOne"
    When the contract is compiled against the shipped files
    Then the method batches "DeriveOne"

  Scenario: A method that declares no batch form reads back empty
    Given a contract using the shipped vocabulary
    When the contract is compiled against the shipped files
    Then the method batches ""

  Scenario Outline: A batch_of naming a method of its own service conforms
    Given a service whose batch method declares batch_of "<named>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then every batch_of conforms

    Examples:
      | named                |
      | Do                   |
      | contract.v1.Svc/Do   |

  Scenario Outline: A batch_of that does not name a method of its own service is refused
    Given a service whose batch method declares batch_of "<named>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "<reason>"

    Examples:
      | named                 | reason                                       |
      | Missing               | names a method the service does not declare  |
      | contract.v1.Other/Do  | names a method of another service            |
      | contract.v1.Svc/Nope  | names a method the service does not declare  |
      | DoMany                | names the RPC itself                         |

  Scenario Outline: A nested_write_of on a children field naming a sibling method conforms
    Given a service whose request carries the field "<field>" naming "<named>"
    When the contract is compiled against the shipped files
    And the nested_write_of declarations are checked
    Then every nested_write_of conforms

    Examples:
      | field                    | named              |
      | repeated Item            | Put                |
      | optional ItemSet         | contract.v1.Svc/Put |
      | repeated Item            | PutWrapped         |
      | optional ItemSet         | PutWrapped         |
      | repeated Item            | contract.v1.Other/Put |
      | optional ItemSet         | contract.v1.Other/Put |

  Scenario Outline: A nested_write_of that is misplaced or names no sibling child write is refused
    Given a service whose request carries the field "<field>" naming "<named>"
    When the contract is compiled against the shipped files
    And the nested_write_of declarations are checked
    Then the nested_write_of is refused as "<reason>"

    Examples:
      | field             | named                 | reason                                                                            |
      | repeated Item     | Missing               | names a method the service does not declare                                       |
      | repeated Item     | other.v1.Other/Put    | names a method of a service in another package                                    |
      | repeated Item     | contract.v1.Nope/Put  | names a method the service does not declare                                       |
      | repeated Item     | contract.v1.Other/Nope | names a method the service does not declare                                       |
      | repeated Item     | contract.v1x.Other/Put | names a method of a service in another package                                     |
      | repeated Item     | contract.Other/Put    | names a method of a service in another package                                     |
      | repeated Item     | contract.v1.sub.Other/Put | names a method of a service in another package                                     |
      | repeated Item     | Other/Put             | names a method of a service in another package                                     |
      | repeated Item     | /Put                  | names a method of a service in another package                                     |
      | repeated Item     | contract.v1.Other/    | names a method the service does not declare                                        |
      | repeated Item     | contract.v1.Other/Put/Extra | names a method the service does not declare                                        |
      | repeated Item     | Create                | names the RPC that carries the field                                              |
      | repeated Item     | Get                   | names a method that is not a unary write (it streams or declares NO_SIDE_EFFECTS) |
      | repeated Item     | Watch                 | names a method that is not a unary write (it streams or declares NO_SIDE_EFFECTS) |
      | repeated Item     | Upload                | names a method that is not a unary write (it streams or declares NO_SIDE_EFFECTS) |
      | repeated Item     | Chat                  | names a method that is not a unary write (it streams or declares NO_SIDE_EFFECTS) |
      | map<string, Item> | Put                   | is on a field that is not `repeated <Child>` or `optional <Child>Set`             |
      | repeated string   | Put                   | is on a field that is not `repeated <Child>` or `optional <Child>Set`             |
      | optional Item     | Put                   | is on a field that is not `repeated <Child>` or `optional <Child>Set`             |
      | repeated Res      | Put                   | is on children of a message the named method does not write                       |
      | repeated Res      | contract.v1.Other/Put | is on children of a message the named method does not write                       |
      | repeated Res      | PutWrapped            | is on children of a message the named method does not write                       |
      | repeated Item     | MoveItem              | is on children of a message the named method does not write                       |

  Scenario: A nested_write_of in a package-less contract names a package-less service
    Given a service whose request carries the field "repeated Item" naming "Other/Put"
    And the contract declares no package
    When the contract is compiled against the shipped files
    And the nested_write_of declarations are checked
    Then every nested_write_of conforms

  Scenario: A nested_write_of whose name another carrier of the request cannot resolve is refused
    Given a service whose request carries the field "repeated Item" naming "PutWrapped"
    And another service takes the same request
    When the contract is compiled against the shipped files
    And the nested_write_of declarations are checked
    Then the nested_write_of is refused as "names a method the service does not declare"

  Scenario: A nested_write_of on a request a read takes is refused
    Given a service whose request carries the field "repeated Item" naming "Put"
    And a read takes the same request
    When the contract is compiled against the shipped files
    And the nested_write_of declarations are checked
    Then the nested_write_of is refused as "is on the request of a method that declares NO_SIDE_EFFECTS"

  Scenario: A nested_write_of on a message no RPC takes is refused
    Given a service whose request carries the field "repeated Item" naming "Put"
    And the field sits on a message no RPC takes
    When the contract is compiled against the shipped files
    And the nested_write_of declarations are checked
    Then the nested_write_of is refused as "is on a message no RPC takes as its input"

  Scenario Outline: A batch method keeps the authorization of the single it names
    Given a service whose single is "<single>" and whose batch is "<batch>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then every batch_of conforms

    Examples:
      | single                         | batch                                       |
      | AUTHENTICATED orders:read      | AUTHENTICATED orders:read                   |
      | AUTHENTICATED orders:a,orders:b | AUTHENTICATED orders:b,orders:a            |
      | PUBLIC                         | PUBLIC                                      |
      | NONE                           | NONE                                        |

  Scenario Outline: A batch method that does not keep the authorization of its single is refused
    Given a service whose single is "<single>" and whose batch is "<batch>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "does not keep the authorization of the method it names"

    Examples:
      | single                    | batch                     |
      | AUTHENTICATED orders:read | PUBLIC                    |
      | AUTHENTICATED orders:read | AUTHENTICATED orders:write |
      | AUTHENTICATED orders:read | AUTHENTICATED orders:read,orders:write |
      | AUTHENTICATED orders:read | NONE                      |
      | NONE                      | AUTHENTICATED orders:read |

  Scenario Outline: A batch method keeps the idempotency level of the single it names
    Given a service whose single declares idempotency "<single>" and whose batch declares "<batch>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then every batch_of conforms

    Examples:
      | single           | batch            |
      | NO_SIDE_EFFECTS  | NO_SIDE_EFFECTS  |
      | IDEMPOTENT       | IDEMPOTENT       |
      | none             | none             |

  Scenario Outline: A batch method that does not keep the idempotency level of its single is refused
    Given a service whose single declares idempotency "<single>" and whose batch declares "<batch>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "does not keep the idempotency level of the method it names (single <single_name>, batch <batch_name>)"

    Examples:
      | single           | batch            | single_name         | batch_name          |
      | NO_SIDE_EFFECTS  | none             | NO_SIDE_EFFECTS     | IDEMPOTENCY_UNKNOWN |
      | NO_SIDE_EFFECTS  | IDEMPOTENT       | NO_SIDE_EFFECTS     | IDEMPOTENT          |
      | IDEMPOTENT       | NO_SIDE_EFFECTS  | IDEMPOTENT          | NO_SIDE_EFFECTS     |
      | none             | IDEMPOTENT       | IDEMPOTENCY_UNKNOWN | IDEMPOTENT          |

  Scenario Outline: A batch method declares ALREADY_EXISTS only when its single does
    Given a service whose single declares errors "<single>" and whose batch declares "<batch>"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then every batch_of conforms

    Examples:
      | single         | batch          |
      | ALREADY_EXISTS | ALREADY_EXISTS |
      | none           | none           |
      | ALREADY_EXISTS | none           |

  Scenario: A batch method that declares ALREADY_EXISTS while its single does not is refused
    Given a service whose single declares errors "NOT_FOUND" and whose batch declares "ALREADY_EXISTS"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "declares ALREADY_EXISTS but the method it names does not"

  Scenario: A keyed single and its keyed batch conform
    Given a single declaring "KEYED,IDEMPOTENT,ALREADY_EXISTS" whose request holds "string idempotency_key = 2;" and a batch of it declaring "KEYED,IDEMPOTENT,ALREADY_EXISTS,INVALID_ARGUMENT" whose request holds "string idempotency_key = 2;"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    And the idempotency_key declarations are checked
    Then every batch_of conforms
    And every idempotency_key conforms

  Scenario: A keyed batch over an unkeyed single is refused
    Given a single declaring "IDEMPOTENT,ALREADY_EXISTS" whose request holds "none" and a batch of it declaring "KEYED,IDEMPOTENT,ALREADY_EXISTS" whose request holds "string idempotency_key = 2;"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "is keyed but the method it names is not"

  Scenario: A keyed single with an unkeyed batch is refused
    Given a single declaring "KEYED,IDEMPOTENT,ALREADY_EXISTS" whose request holds "string idempotency_key = 2;" and a batch of it declaring "IDEMPOTENT,ALREADY_EXISTS" whose request holds "none"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "is not keyed but the method it names is"

  Scenario Outline: An unkeyed pair keeps the single's level and errors whatever the marker says
    Given a single declaring "<single>" whose request holds "none" and a batch of it declaring "<batch>" whose request holds "none"
    When the contract is compiled against the shipped files
    And the batch_of declarations are checked
    Then the batch_of is refused as "<reason>"

    Examples:
      | single     | batch                       | reason                                                                                       |
      | UNKEYED    | UNKEYED,IDEMPOTENT          | does not keep the idempotency level of the method it names (single IDEMPOTENCY_UNKNOWN, batch IDEMPOTENT) |
      | IDEMPOTENT | IDEMPOTENT,ALREADY_EXISTS   | declares ALREADY_EXISTS but the method it names does not                                      |

  Scenario Outline: A keyed single without a top-level singular string idempotency_key is refused
    Given a single declaring "KEYED,IDEMPOTENT,ALREADY_EXISTS" whose request holds "<field>" and a batch of it declaring "none" whose request holds "none"
    When the contract is compiled against the shipped files
    And the idempotency_key declarations are checked
    Then the idempotency_key is refused as "is keyed but its request has no top-level string idempotency_key"

    Examples:
      | field                                |
      | none                                 |
      | optional string idempotency_key = 2; |
      | repeated string idempotency_key = 2; |
      | int64 idempotency_key = 2;           |

  Scenario Outline: A keyed single that is not IDEMPOTENT or is a read is refused
    Given a single declaring "<single>" whose request holds "string idempotency_key = 2;" and a batch of it declaring "none" whose request holds "none"
    When the contract is compiled against the shipped files
    And the idempotency_key declarations are checked
    Then the idempotency_key is refused as "<reason>"

    Examples:
      | single                                | reason                                                  |
      | KEYED,ALREADY_EXISTS                  | is keyed but declares IDEMPOTENCY_UNKNOWN, not IDEMPOTENT |
      | KEYED,NO_SIDE_EFFECTS,ALREADY_EXISTS  | is keyed but declares NO_SIDE_EFFECTS                   |
      | KEYED,IDEMPOTENT                      | is keyed but does not declare ALREADY_EXISTS for a reused key |
      | KEYED,IDEMPOTENT,INVALID_ARGUMENT     | is keyed but does not declare ALREADY_EXISTS for a reused key |

  Scenario: A method that is not keyed passes whatever its request holds
    Given a single declaring "IDEMPOTENT" whose request holds "optional string idempotency_key = 2;" and a batch of it declaring "none" whose request holds "none"
    When the contract is compiled against the shipped files
    And the idempotency_key declarations are checked
    Then every idempotency_key conforms

  Scenario Outline: Batch policy discovery refuses ambiguous or noncanonical shapes
    Given a contract with the batch policy shape "<shape>"
    When the contract is compiled against the shipped files
    And the batch policy is discovered
    Then the batch policy is refused as "<reason>"

    Examples:
      | shape                         | reason                        |
      | multiple siblings             | has multiple batch siblings   |
      | no repeated string key        | needs one repeated string key |
      | multiple repeated string keys | needs one repeated string key |
      | items and string key          | needs one repeated string key |
      | list items                    | needs one repeated string key |
      | non-plural key                | key must be plural            |
      | missing matching single key   | lacks matching single key     |
      | get without results           | lacks canonical batch outcomes |
      | list without groups           | lacks canonical batch outcomes |

  Scenario Outline: Batch policy discovery derives canonical read keys and outcomes
    Given a contract with the batch policy shape "<shape>"
    When the contract is compiled against the shipped files
    And the batch policy is discovered
    Then the discovered batch policy has kind "<kind>" and outcomes "<outcomes>"

    Examples:
      | shape | kind | outcomes |
      | get   | get  | results  |
      | list  | list | groups   |
      | items | items | results |

  Scenario: A declared list stream exposes stream paging policy
    Given a contract with the batch policy shape "stream"
    When the contract is compiled against the shipped files
    And the stream paging policy is discovered
    Then the discovered paging policy streams the declared list with its canonical fields

  Scenario Outline: The extension numbers are the reserved ones
    Given a contract using the shipped vocabulary
    When the contract is compiled against the shipped files
    Then the extension "<extension>" has number <number>

    Examples:
      | extension           | number  |
      | bones.v1.resource             | 5102361 |
      | bones.v1.call_shape           | 5102362 |
      | bones.v1.automation_trigger   | 5102363 |
      | bones.v1.automation_action    | 5102364 |
      | bones.v1.classification       | 5102365 |
      | bones.v1.automation_templates | 5102366 |
      | bones.v1.batch_of             | 5102367 |
      | bones.v1.meaning              | 5102368 |
      | bones.v1.instance_of          | 5102369 |
      | bones.v1.defaulted_from       | 5102370 |
      | bones.v1.list_stream_of       | 5102371 |
      | bones.v1.nested_write_of      | 5102373 |
      | bones.v1.format               | 5102377 |
      | bones.v1.references           | 5102378 |
      | bones.v1.output_only          | 5102379 |
      | bones.v1.error_args           | 5102380 |
      | bones.v1.invitation_reference_namespaces | 5102381 |
      | bones.v1.guard_factory        | 5102383 |
      | bones.v1.enforced_permissions | 5102384 |
      | bones.v1.permission_key       | 5102385 |
      | bones.v1.default_roles        | 5102386 |
      | bones.v1.translatable         | 5102388 |
      | bones.v1.agent_disclosure     | 5102390 |
      | bones.v1.subject_check        | 5102391 |
      | bones.v1.relay_only_capabilities | 5102392 |

  Scenario: Default roles are shipped vocabulary a product declares on a service
    Given a contract declaring the default role "billing:front-desk" labelled "Front desk" over "billing.orders, billing.payments"
    When the contract is compiled against the shipped files
    Then its only default role is "billing:front-desk" labelled "Front desk" over "billing.orders, billing.payments"
    And its only default role includes no role and consumes no group

  Scenario: A default role composes other roles and consumed groups
    Given a contract declaring the default role "billing:front-desk" including "member, viewer" and consuming "notify.templates, people.directory"
    When the contract is compiled against the shipped files
    Then its only default role includes "member, viewer" and consumes "notify.templates, people.directory"
    And the field "includes" of "bones.v1.DefaultRole" is a repeated string numbered 4
    And the field "consumed_groups" of "bones.v1.DefaultRole" is a repeated string numbered 5

  Scenario: A default role labelled with a plain string does not compile
    Given a contract declaring a default role with the plain string label "Front desk"
    When the contract is compiled against the shipped files
    Then compilation fails

  Scenario Outline: The call shape enum values are fixed
    Given a contract using the shipped vocabulary
    When the contract is compiled against the shipped files
    Then the enum "bones.v1.CallShape" declares "<name>" as <number>
    And the enum "bones.v1.CallShape" declares exactly 6 values

    Examples:
      | name                        | number |
      | CALL_SHAPE_UNSPECIFIED      | 0      |
      | CALL_SHAPE_UNARY            | 1      |
      | CALL_SHAPE_CLIENT_STREAM    | 2      |
      | CALL_SHAPE_FINITE_STREAM    | 3      |
      | CALL_SHAPE_UNBOUNDED_STREAM | 4      |
      | CALL_SHAPE_LONG_RUNNING     | 5      |

  Scenario Outline: Field behavior declared on a contract field reads back
    Given a contract whose field is declared "<behavior>"
    When the contract is compiled against the shipped files
    Then the field behavior reads back as "<behavior>"

    Examples:
      | behavior    |
      | REQUIRED    |
      | OUTPUT_ONLY |
      | IMMUTABLE   |
      | INPUT_ONLY  |

  Scenario: The MCP projection carries a title and the additive hint
    Given a contract declaring a method with MCP title "Reserve a table"
    When the contract is compiled against the shipped files
    Then the method MCP title is "Reserve a table"
    And the MCP projection has exactly the fields "title, additive"

  Scenario: A contract setting the retired MCP shape does not compile
    Given a contract declaring a method with the retired MCP shape set
    When the contract is compiled against the shipped files
    Then compilation fails

  Scenario: A domain event declared as a trigger reads back its label
    Given a contract declaring its event a trigger labelled "Departure confirmed"
    When the contract is compiled against the shipped files
    Then the trigger label is "Departure confirmed"

  Scenario Outline: A public RPC declared as an action reads back its effect
    Given a contract declaring its RPC an action labelled "Confirm a departure" with effect "<effect>"
    When the contract is compiled against the shipped files
    Then the action label is "Confirm a departure"
    And the action effect is "<effect>"

    Examples:
      | effect                           |
      | ACTION_EFFECT_PURE               |
      | ACTION_EFFECT_EPHEMERAL          |
      | ACTION_EFFECT_COMPENSABLE        |
      | ACTION_EFFECT_POINT_OF_NO_RETURN |

  Scenario: An action's grant is its RPC's authz requirement and nothing else
    Given a contract declaring its RPC an action labelled "Confirm a departure" with effect "ACTION_EFFECT_COMPENSABLE"
    When the contract is compiled against the shipped files
    Then the action's RPC requires exactly "departure:confirm"
    And the action declaration has no field naming a scope, grant or requirement

  Scenario Outline: A guardrail is a declaration flag on the action
    Given a contract declaring its RPC an action with the guardrail "<flag>"
    When the contract is compiled against the shipped files
    Then the action guardrail "<flag>" is set
    And the action guardrail "<other>" is not set

    Examples:
      | flag            | other           |
      | person_reserved | planner_pinned  |
      | planner_pinned  | person_reserved |

  Scenario: A read action declares how a form picks one of its entities
    Given a contract declaring a read action resolving entities by "query" into "departures"
    When the contract is compiled against the shipped files
    Then the action resolves search text in "query" to candidates in "departures"
    And the action declares no lookup of a saved value

  Scenario: A read action declares how a form finds a saved entity again
    Given a contract declaring a read action resolving entities by "query" into "departures" and looking saved values up through "BatchGetDepartures"
    When the contract is compiled against the shipped files
    Then the action resolves search text in "query" to candidates in "departures"
    And the action looks saved values up through "BatchGetDepartures"

  Scenario Outline: A classified field reads back its classification
    Given a contract whose field is classified "<classification>"
    When the contract is compiled against the shipped files
    Then the field classification reads back as "<classification>"

    Examples:
      | classification                   |
      | DATA_CLASSIFICATION_PUBLIC       |
      | DATA_CLASSIFICATION_INTERNAL     |
      | DATA_CLASSIFICATION_CONFIDENTIAL |
      | DATA_CLASSIFICATION_RESTRICTED   |

  Scenario: A field left unclassified stays distinguishable from every classification
    Given a contract declaring its event a trigger labelled "Departure confirmed"
    When the contract is compiled against the shipped files
    Then the field carries no classification
    And the field classification reads back as "DATA_CLASSIFICATION_UNSPECIFIED"
    And no classified value of "bones.v1.DataClassification" has number 0

  Scenario: A template the product ships reads back its trigger and steps
    Given a contract shipping a template "notify_on_confirmed" that calls "contract.v1.Svc.Do" when "contract.v1.Thing" fires
    When the contract is compiled against the shipped files
    Then the template "notify_on_confirmed" is triggered by "contract.v1.Thing"
    And the first step of template "notify_on_confirmed" calls "contract.v1.Svc.Do"
    And the first step of template "notify_on_confirmed" binds "id" from the trigger field "id"

  Scenario Outline: A template step of a generic dispatch kind does not compile
    Given a contract shipping a template whose step is of kind "<kind>"
    When the contract is compiled against the shipped files
    Then compilation fails

    Examples:
      | kind      |
      | raw_http  |
      | raw_proto |
      | shell     |
      | sql       |

  Scenario: The signed manifest carries the product and its whole surface unchanged
    Given a contract shipping a template "notify_on_confirmed" that calls "contract.v1.Svc.Do" when "contract.v1.Thing" fires
    When the contract is compiled against the shipped files
    And a manifest for product "itinerwiz" is compiled from the contract and served with its signature
    Then the served manifest bytes are the bytes that were signed
    And the served manifest names product "itinerwiz"
    And the served manifest carries the trigger "contract.v1.Thing", the action "contract.v1.Svc.Do" and the template "notify_on_confirmed"
    And the action "contract.v1.Svc.Do" in the served manifest has the grant "departure:confirm"
    And the served manifest schema classifies "contract.v1.Thing" field "id" as "DATA_CLASSIFICATION_INTERNAL"
