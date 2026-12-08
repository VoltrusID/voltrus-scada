{{- define "voltrus.name" -}}{{ .Release.Name | trunc 40 | trimSuffix "-" }}{{- end }}

{{- define "voltrus.labels" -}}
app.kubernetes.io/name: voltrus-scada
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ include "voltrus.tag" . | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ .Chart.Name }}-{{ .Chart.Version }}
{{- end }}

{{- define "voltrus.selector" -}}
app.kubernetes.io/name: voltrus-scada
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: node
{{- end }}

{{- define "voltrus.tag" -}}{{ .Values.image.tag | default .Chart.AppVersion }}{{- end }}

{{- define "voltrus.image" -}}
{{- if .Values.image.digest -}}
{{ .Values.image.repository }}@{{ .Values.image.digest }}
{{- else -}}
{{ .Values.image.repository }}:{{ include "voltrus.tag" . }}
{{- end -}}
{{- end }}

{{- define "voltrus.secretName" -}}{{ .Values.auth.existingSecret | default (printf "%s-secrets" (include "voltrus.name" .)) }}{{- end }}

{{- define "voltrus.pair" -}}{{ eq .Values.mode "pair" }}{{- end }}

{{/* Restricted Pod Security: non-root, read-only root filesystem, no capabilities. */}}
{{- define "voltrus.podSecurity" -}}
{{- if .Values.podSecurity.enabled }}
securityContext:
  runAsNonRoot: true
  runAsUser: 10001
  runAsGroup: 10001
  fsGroup: 10001
  seccompProfile: {type: RuntimeDefault}
{{- end }}
{{- end }}
{{- define "voltrus.containerSecurity" -}}
{{- if .Values.podSecurity.enabled }}
securityContext:
  allowPrivilegeEscalation: false
  readOnlyRootFilesystem: true
  capabilities: {drop: [ALL]}
{{- end }}
{{- end }}
