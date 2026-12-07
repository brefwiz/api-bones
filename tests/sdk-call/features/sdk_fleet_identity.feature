# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A call to a host of the fleet is made with the caller's workload identity or not at all

  A base address that names a workload of the fleet (a single DNS label, or a
  host ending in `.svc` or `.svc.cluster.local`) is called over https with a
  client certificate: the caller's workload identity, an identity the env
  presents, or one the platform transport holds. A call over plain http is
  refused when the SDK is opened at it. A call through a transport that holds no
  client certificate, or through any transport not built on the platform
  transport, is refused before anything is sent. Each refusal is one typed error
  on every target and never falls back to the public net.

  Background:
    Given the caller is anonymous

  @state:error
  Scenario: A call to an in-fleet host over plain http is refused before it is sent
    Given the SDK is opened at "http://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "INSECURE_IN_FLEET"
    And the call is refused by the emitter "bones" as "failed_precondition" with the platform code "PRECONDITION_FAILED"
    And the server served 0 request(s) to GetWidget

  @state:error
  Scenario: A call to an in-fleet host from a host with no workload identity, over a transport holding no client certificate, is refused before it is sent
    Given the host has no workload identity
    And the SDK is opened at "https://billing.prod.svc"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WORKLOAD_IDENTITY_UNAVAILABLE"
    And the call is refused by the emitter "bones" as "unavailable" with the platform code "SERVICE_UNAVAILABLE"
    And the server served 0 request(s) to GetWidget
