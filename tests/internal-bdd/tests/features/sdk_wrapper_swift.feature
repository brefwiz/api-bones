# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A Layer 2 crate generates the Swift package that fronts its uniffi build

  The Swift wrapper of a Layer 2 crate is the one package a surface lists as
  its swift target: one crate, one package. It copies the uniffi bindings it
  is given as they are and takes no root, pin or verifier. Generation is
  refused when no bindings directory is passed, when the bindings directory
  holds no file, when the bindings lack a function the package calls or declare
  it with other labels or effects than the package's call has, when no
  surface lists a swift package, when two packages are listed, when a surface
  that lists the package names an endpoint the crate does not serve, when a
  parameter of an export is a Swift keyword, and when a client's options message
  declares a field that carries a root, a certificate, a pin, a verifier, a
  TLS setting or a trust decision, or declares a oneof. The members of a oneof
  an args message declares are one parameter of an enum; a list's page size
  in a oneof and a oneof named as another parameter are refused. An export of a surface that does not list
  the package belongs to another package and is left out.

  After any read of the walk by pages, whether the list ran out or the read
  failed, the wrapper does not cancel the list: the core already ended it, or a
  pending read still owns it. Leaving the walk early, or a page that does not
  decode, leaves the list through the core.

  @state:happy
  Scenario: The package of the test service is generated with its client
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    When the Swift wrapper is generated
    Then the generation succeeded
    And the package writes the file "Package.swift"
    And the package writes the file "Sources/ApiBonesTestService/ApiBonesClient.swift"
    And the package writes the file "Sources/ApiBonesTestService/Errors.swift"
    And the package writes the file "Sources/ApiBonesTestServiceFFI/api_bones_sdk_ffi.swift"
    And the client entry takes only "baseUrl: String?, host: FfiHost, options: ApiBonesSdkOptions = ApiBonesSdkOptions()"
    And no written source names a root, pin or verifier

  @state:happy
  Scenario: An export that takes its arguments message whole has one parameter per field
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    When the Swift wrapper is generated
    Then the generation succeeded
    And the client source declares "public static func echoFields(name: String, quantity: UInt32, active: Bool, ratio: Double, offset: Int64, note: String, limit: Int32, serial: UInt64) throws -> Contract_Sdk_V1_EightFields"

  @state:happy
  Scenario: The walk by pages leaves a list that ran out or whose read failed to the core
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    When the Swift wrapper is generated
    Then the generation succeeded
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" holds "} catch let error as ApiBonesError { reading = false throw error }"
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" holds "guard let bytes else { reading = false return nil }"
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" leaves the list through the core 1 time(s)
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" cancels the list 0 time(s)

  @state:error
  Scenario: A walk by pages left early or meeting a page that does not decode leaves the list through the core
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    When the Swift wrapper is generated
    Then the generation succeeded
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" holds "deinit { leave() }"
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" holds "} catch { leave() throw ApiBonesError.mapped(error) }"
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" leaves the list through the core 1 time(s)
    And the list reader in "Sources/ApiBonesTestService/Pages.swift" cancels the list 0 time(s)

  @state:error
  Scenario: A run without bindings is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And no bindgen output is given
    When the Swift wrapper is generated
    Then the generation is refused with "--bindings is required: `wrapper swift` copies the uniffi bindgen output"

  @state:error
  Scenario: An empty bindings directory is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the bindgen output is an empty directory
    When the Swift wrapper is generated
    Then the generation is refused with "holds no file"

  @state:error
  Scenario: Bindings that lack a function the package calls are refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the bindgen output no longer declares the function "apiBonesEventsclientWatch"
    When the Swift wrapper is generated
    Then the generation is refused with "func apiBonesEventsclientWatch(client:args:ctx:) async throws"

  @state:error
  Scenario: Bindings that declare a function the package calls with other labels are refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the bindgen output declares "apiBonesNumbersclientClamp(args: Data)" as "apiBonesNumbersclientClamp(req: Data)"
    When the Swift wrapper is generated
    Then the generation is refused with "func apiBonesNumbersclientClamp(args:) throws"

  @state:happy
  Scenario: The members of a declared oneof are one parameter of an enum
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the contract declares the fields "limit" through "serial" as the oneof "grant_target"
    When the Swift wrapper is generated
    Then the generation succeeded
    And the client source declares "public enum EightFieldsGrantTarget: Sendable {"
    And the client source declares "case serial(UInt64)"
    And the client source declares "public static func echoFields(name: String, quantity: UInt32, active: Bool, ratio: Double, offset: Int64, note: String, grantTarget: EightFieldsGrantTarget) throws -> Contract_Sdk_V1_EightFields"
    And the client source declares "case .serial(let value): args.serial = value"

  @state:error
  Scenario: A client options message that declares a oneof is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the numbers client's options declare the oneof "scope"
    When the Swift wrapper is generated
    Then the generation is refused with "declare the oneof `contract.sdk.v1.NumbersOptions.scope`, which options cannot spell"

  @state:error
  Scenario: A list page size that is a member of a oneof is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the contract declares the fields "page_size" through "page_size" as the oneof "paging"
    When the Swift wrapper is generated
    Then the generation is refused with "the page size of a list cannot be a member of a oneof"

  @state:error
  Scenario: A oneof named as another parameter is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the contract renames the field "note" to "grantTarget"
    And the contract declares the fields "limit" through "serial" as the oneof "grant_target"
    When the Swift wrapper is generated
    Then the generation is refused with "another parameter is already named `grantTarget`"

  @state:error
  Scenario: A SPEC that lists no swift package is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the SPEC declares no swift package
    When the Swift wrapper is generated
    Then the generation is refused with "no sdk_surfaces entry lists a swift target package"

  @state:error
  Scenario: A package that cannot name a Swift module is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the SPEC names the swift package "9-bad"
    When the Swift wrapper is generated
    Then the generation is refused with "cannot name a Swift module"

  @state:error
  Scenario: Two swift packages are refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the SPEC declares the extra swift package "Other"
    When the Swift wrapper is generated
    Then the generation is refused with "more than one swift package"

  @state:error
  Scenario: A surface that lists the package and names an endpoint the crate does not serve is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the surface names the endpoint "contract.v1.NumbersService/Unserved"
    When the Swift wrapper is generated
    Then the generation is refused with "names endpoint `contract.v1.NumbersService/Unserved`, which no export of `api-bones-test-service-l2` serves"

  @state:happy
  Scenario: An export of a surface that does not list the package is left out
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the exports' surface is no swift target
    When the Swift wrapper is generated
    Then the generation succeeded
    And the client source never names "echoFields"

  @state:error
  Scenario: A parameter that is a Swift keyword is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the contract renames the field "note" to "class"
    When the Swift wrapper is generated
    Then the generation is refused with "parameter `class` is a Swift keyword"

  @state:error
  Scenario Outline: An options field that carries a root, pin or verifier is refused
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    And the numbers client's options declare the field "<field>"
    When the Swift wrapper is generated
    Then the generation is refused with "option `NumbersOptions.<field>`"
    And the refusal says "transport trust"

    Examples:
      | field        |
      | ca_pem       |
      | pinned_hash  |
      | tls_mode     |

  @state:happy
  Scenario: A test_only export is no part of the Swift package
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    When the Swift wrapper is generated
    Then the generation succeeded
    And no written file names "seededPageSize"

  @state:happy
  Scenario: A host states the refusal its caller is to read
    Given the test service's Layer 2 crate, its SPEC and its swift bindgen output
    When the Swift wrapper is generated
    Then the generation succeeded
    And the errors source declares "public func sourceRefusal(_ error: ApiBonesError) throws -> Data {"
    And the errors source declares "answer.refusal = refusal"
    And the errors source declares "public func sourceRefusal(code: String, emitter: String, platform: String, connectCode: String, message: String) throws -> Data {"
