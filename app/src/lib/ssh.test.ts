import { expect, test } from "vitest";
import { base, sshFolder } from "./words";

test("remote folder labels identify the machine", () => {
  expect(base("ssh://build/tmp/project")).toBe("build · project");
  expect(base("ssh://build/")).toBe("build · /");
  expect(base("C:/tmp/project")).toBe("project");
});

test("SSH folders need an alias and an absolute Unix path", () => {
  expect(sshFolder("ssh://dev-1/Åsa's folder")).toBeTruthy();
  for (const bad of ["ssh://", "ssh://dev", "ssh://-v/path", "ssh://user@host/path", "ssh://host:22/path", "ssh://host/\n"]) {
    expect(sshFolder(bad)).toBeFalsy();
  }
});
