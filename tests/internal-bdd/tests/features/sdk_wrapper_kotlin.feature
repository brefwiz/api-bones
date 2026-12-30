# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A Layer 2 crate generates the Kotlin package that fronts its native build

  The Kotlin wrapper of a Layer 2 crate is the one package the SPEC declares as
  a kotlin target. It copies the bindgen output as Layer 1 and writes a client
  entry that takes only the server's `baseUrl` and a host, plus the error and
  paging sources, the Gradle and buf files and the API surface. No symbol it
  writes takes a trust root, pin or verifier. Every hook of the host runs in a
  guard that answers a fixed value when it throws, so no host text reaches the
  core. An export of a surface that is not a kotlin target belongs to another
  package and is left out. Generation is refused, and no
  package is written, when the SPEC declares no kotlin package or more than
  one, when the package is not a lower-case dotted name, when the bindgen output is missing,
  empty, declares no `FfiHandle` or lacks a function the package calls, and
  when a client's options message declares a field that names an entry
  parameter or a trust, pin, verifier or transport setting, or declares a
  oneof. The members of a oneof an args message declares are one parameter of a
  sealed class; a case that would hide a type of its name, a list's page size
  in a oneof and a oneof named as another parameter are refused.

  After any read of the walk by pages, whether the list ran out or the read
  failed, the wrapper does not leave the list: the core already ended it, or a
  pending read still owns it. Leaving the walk early, or a page that does not
  decode, leaves it through the core's `leave()`.

  @state:happy
  Scenario: The test service generates its Kotlin package and client
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the package writes the file "build.gradle.kts"
    And the client entry takes only "baseUrl: String?, host: FfiHost, options: ApiBonesSdkOptions = ApiBonesSdkOptions()"
    And no written source names a root, pin or verifier

  @state:happy
  Scenario: A host hook that throws answers a fixed refusal and its text never crosses
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the client source declares "private class GuardedHost(private val host: FfiHost) : FfiHost"
    And the client source declares "try { host.credential(refresh) } catch (refused: Throwable) { throw FfiException.Call(ByteArray(0)) }"
    And the client source declares "try { host.anonymous() } catch (refused: Throwable) { false }"
    And the client source declares "try { host.unauthenticated() } catch (refused: Throwable) { }"
    And the client source declares "try { host.spanStart(start) } catch (refused: Throwable) { ByteArray(0) }"
    And the client source declares "try { host.spanEnd(end) } catch (refused: Throwable) { }"
    And the client source declares "NumbersClientFfi(baseUrl, hostGuard, "
    And the client source never names "refused."
    And the client source never names "UncaughtExceptionHandler"
    And the client source never names "printStackTrace"

  @state:happy
  Scenario: An export that takes its arguments message whole has one parameter per field
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the client source declares "fun echoFields(name: String, quantity: UInt, active: Boolean, ratio: Double, offset: Long, note: String, limit: Int, serial: ULong): contract.sdk.v1.Numbers.EightFields"

  @state:happy
  Scenario: The walk by pages leaves a list that ran out or whose read failed to the core
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" holds "catch (e: ApiBonesError) { owned = false throw e }"
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" holds "if (bytes == null) { owned = false break }"
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" leaves the list 1 time(s)
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" cancels the list 0 time(s)

  @state:error
  Scenario: A walk by pages left early or meeting a page that does not decode cancels the list
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" holds "var owned = true try {"
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" holds "emit(pageOf(bytes, decode)) } } finally { if (owned) ffi.leave() }"
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" leaves the list 1 time(s)
    And the walk by pages in "src/main/kotlin/com/brefwiz/apibones/testservice/Pages.kt" cancels the list 0 time(s)

  @state:happy
  Scenario: The members of a declared oneof are one parameter of a sealed class
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the contract declares the fields "limit" through "serial" as the oneof "grant_target"
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the client source declares "sealed class EightFieldsGrantTarget {"
    And the client source declares "data class Serial(val value: ULong) : EightFieldsGrantTarget()"
    And the client source declares "fun echoFields(name: String, quantity: UInt, active: Boolean, ratio: Double, offset: Long, note: String, grantTarget: EightFieldsGrantTarget): contract.sdk.v1.Numbers.EightFields"
    And the client source declares "is EightFieldsGrantTarget.Serial -> builder.setSerial("

  @state:error
  Scenario: A client options message that declares a oneof is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the numbers client's options declare the oneof "scope"
    When the Kotlin wrapper is generated
    Then the generation is refused with "declare the oneof `contract.sdk.v1.NumbersOptions.scope`, which options cannot spell"

  @state:error
  Scenario: A oneof case that would hide a type is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the contract renames the field "note" to "string"
    And the contract declares the fields "string" through "string" as the oneof "target"
    When the Kotlin wrapper is generated
    Then the generation is refused with "the case `String` would hide a type of that name"

  @state:error
  Scenario: A list page size that is a member of a oneof is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the contract declares the fields "page_size" through "page_size" as the oneof "paging"
    When the Kotlin wrapper is generated
    Then the generation is refused with "the page size of a list cannot be a member of a oneof"

  @state:error
  Scenario: A oneof named as another parameter is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the contract renames the field "note" to "grantTarget"
    And the contract declares the fields "limit" through "serial" as the oneof "grant_target"
    When the Kotlin wrapper is generated
    Then the generation is refused with "another parameter is already named `grantTarget`"

  @state:error
  Scenario: A SPEC that declares no kotlin package is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the SPEC declares no kotlin package
    When the Kotlin wrapper is generated
    Then the generation is refused with "no sdk_surfaces entry lists a kotlin target package"

  @state:error
  Scenario: A SPEC that declares two kotlin packages is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the SPEC declares the extra kotlin package "com.brefwiz.other"
    When the Kotlin wrapper is generated
    Then the generation is refused with "a wrapper is one package"

  @state:error
  Scenario: A package that is not a lower-case dotted name is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the SPEC names the kotlin package "Com.Brefwiz-Bad"
    When the Kotlin wrapper is generated
    Then the generation is refused with "not a lower-case dotted name"

  @state:happy
  Scenario: An export of a surface that is no kotlin target is left out
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the exports' surface is no kotlin target
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the client source never names "echoFields"
    And the client source never names "NumbersClientFfi"

  @state:error
  Scenario: An empty bindgen output is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the bindgen output is an empty directory
    When the Kotlin wrapper is generated
    Then the generation is refused with "holds no file"

  @state:error
  Scenario: A bindgen output that declares no FfiHandle is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the bindgen output declares no FfiHandle
    When the Kotlin wrapper is generated
    Then the generation is refused with "declare no FfiHandle"

  @state:error
  Scenario: A bindgen output that lacks a function the package calls is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the bindgen output no longer declares the function "apiBonesNumbersclientClamp"
    When the Kotlin wrapper is generated
    Then the generation is refused with "the bindings declare no `apiBonesNumbersclientClamp` in a Kotlin package"

  @state:error
  Scenario: A missing bindgen output is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the bindgen output directory does not exist
    When the Kotlin wrapper is generated
    Then the generation is refused with "cannot read"

  @state:error
  Scenario: A client option that names a certificate is refused
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    And the numbers client's options declare the field "ca_pem"
    When the Kotlin wrapper is generated
    Then the generation is refused with "option `NumbersOptions.ca_pem` names transport trust"

  @state:happy
  Scenario: A test_only export is no part of the Kotlin package
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And no written file names "seededPageSize"

  @state:happy
  Scenario: A host states the refusal its caller is to read
    Given the test service's Layer 2 crate, its SPEC and its kotlin bindgen output
    When the Kotlin wrapper is generated
    Then the generation succeeded
    And the errors source declares "fun sourceRefusal(error: ApiBonesError): ByteArray"
    And the errors source declares ".setRefusal(error.call.toBuilder().clearPage().clearWire())"
    And the errors source declares "fun sourceRefusal(code: String, emitter: String, platform: String, connectCode: String, message: String): ByteArray"
