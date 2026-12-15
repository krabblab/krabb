# Packs the binaries of a Linux release archive; build.sh passes the version and the archive.
Name: krabb
Version: %{krabb_version}
Release: 1
Summary: Small, self-hosted agent
License: Apache-2.0
URL: https://krabb.sh
Requires: glibc >= 2.28

# The binaries come stripped from the release build, which may be another architecture.
%global debug_package %{nil}
%global __strip /bin/true

%description
Krabb answers in your terminal and your chat apps, with the model you choose.

%install
cd %{krabb_unpacked}
install -Dm755 -t %{buildroot}%{_bindir} bin/krabb bin/krabb-daemon
install -Dm644 -t %{buildroot}%{_licensedir}/krabb LICENSE NOTICE
install -d %{buildroot}%{_datadir}/krabb

printf '{"by": "The rpm package", "update": "%s"}\n' \
    'sudo dnf install ./krabb-<version>-1.%{_target_cpu}.rpm' \
    > %{buildroot}%{_datadir}/krabb/krabb.managed

%files
%{_bindir}/krabb
%{_bindir}/krabb-daemon
%{_datadir}/krabb
%license %{_licensedir}/krabb/LICENSE
%license %{_licensedir}/krabb/NOTICE
