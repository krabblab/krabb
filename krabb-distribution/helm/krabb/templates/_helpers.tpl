{{- define "krabb.name" -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "krabb.labels" -}}
app.kubernetes.io/name: krabb
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{- define "krabb.selector" -}}
app.kubernetes.io/name: krabb
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}
